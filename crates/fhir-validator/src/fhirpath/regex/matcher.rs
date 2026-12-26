//! Runs a parsed pattern. Choices to come back to are kept on an explicit stack, so long input
//! cannot overflow the call stack.

use crate::budget::push;
use super::parser::{Behind, Case, Class, Kind, Node, Parsed, UNLIMITED, Width, fold, is_unicode_word, line_ending};
use super::{Captures, Error};
use crate::characters::{self, category, is_letter_or_digit};
use crate::units::{width, width_before};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug)]
enum Step {
    Set(Class),
    /// Repeats a single character, which needs no loop bookkeeping.
    SetRepeat { set: Class, min: u32, max: u32, kind: Kind },
    /// Continues at the first target, and at the others if that fails.
    Fork(Vec<usize>),
    Jump(usize),
    SaveStart(usize),
    SaveEnd(usize),
    LoopStart(usize),
    Loop(Loop),
    /// Repeats a group that is always as long (Java's `GroupCurly`). The steps after this one up to `Accept` are one round.
    Rounds { group: Option<usize>, min: u32, max: u32, lazy: bool, next: usize },
    /// Runs the steps after this one as a separate match ending at `Accept`.
    Look { behind: Option<Behind>, negate: bool, next: usize },
    Atomic { next: usize, reaches: bool },
    Accept,
    Reference { group: usize, case: Case },
    LastMatch,
    Grapheme,
    CanonicalSet(Class),
    GraphemeBoundary,
    /// One round of a repeat has matched up to here.
    Reached,
    Start { multiline: bool, unix: bool },
    End { multiline: bool, unix: bool },
    InputEnd,
    WordBoundary { negate: bool, unicode: bool },
}

#[derive(Debug, Clone, Copy)]
struct Loop {
    slot: usize,
    min: u32,
    max: u32,
    lazy: bool,
    body: usize,
    /// Each round is matched for itself, as Java does it with all that is not a group, and with groups that are always as long.
    is_apart: bool,
    /// Where going round again has failed, it is not tried again. Java does this for loops that are
    /// not inside others, which makes many exponential patterns harmless.
    remembers: bool,
}

#[derive(Debug)]
pub struct Program {
    steps: Vec<Step>,
    groups: usize,
    loops: usize,
    /// The pattern can only match at the start of the text.
    anchored: bool,
    by_characters: bool,
    has_references: bool,
    /// How many repeats the node being compiled is in.
    depth: usize,
}

fn has_references(node: &Node) -> bool {
    match node {
        Node::Reference { .. } => true,
        Node::Seq(all) | Node::Alt(all) => all.iter().any(has_references),
        Node::Capture(node, _) | Node::Atomic(node) | Node::Group(node) => has_references(node),
        Node::Repeat { node, .. } | Node::Look { node, .. } => has_references(node),
        _ => false,
    }
}

/// Whether it matters that a repeat matches each round for itself: `\R` is the only part with a choice that Java takes for one that
/// is always as long.
fn has_line_end(node: &Node) -> bool {
    match node {
        Node::LineEnd | Node::CanonicalSet(_) => true,
        Node::Seq(all) | Node::Alt(all) => all.iter().any(has_line_end),
        Node::Capture(node, _) | Node::Group(node) | Node::Repeat { node, .. } => has_line_end(node),
        _ => false,
    }
}

impl Program {
    pub fn new(parsed: &Parsed) -> Program {
        let (node, groups) = (&parsed.node, parsed.groups);
        let anchored = match node {
            Node::Start { multiline, .. } => !multiline,
            Node::Seq(all) => matches!(all.first(), Some(Node::Start { multiline: false, .. })),
            _ => false,
        };
        let mut program = Program {
            steps: Vec::new(),
            groups,
            loops: 0,
            anchored,
            by_characters: parsed.by_characters,
            has_references: has_references(node),
            depth: 0,
        };
        program.compile(node);
        program.steps.push(Step::Accept);
        program
    }

    fn push(&mut self, step: Step) -> usize {
        push(&mut self.steps, step);
        self.steps.len() - 1
    }

    fn compile(&mut self, node: &Node) {
        match node {
            Node::Empty => {}
            Node::Set(set) => {
                self.push(Step::Set(set.clone()));
            }
            Node::Seq(all) => all.iter().for_each(|n| self.compile(n)),
            Node::Alt(all) => self.alternatives(all),
            Node::Capture(node, group) => {
                self.push(Step::SaveStart(*group));
                self.compile(node);
                self.push(Step::SaveEnd(*group));
            }
            Node::Repeat { node, min, max, kind } => self.repeat(node, *min, *max, *kind),
            Node::Look { node, behind, negate } => {
                let at = self.push(Step::Accept);
                self.compile(node);
                self.push(Step::Accept);
                let next = self.steps.len();
                self.steps[at] = Step::Look { behind: *behind, negate: *negate, next };
            }
            Node::Atomic(node) => {
                let at = self.steps.len();
                self.atomic(|p| p.compile(node));
                if let Step::Atomic { reaches, .. } = &mut self.steps[at] {
                    *reaches = true;
                }
            }
            Node::Group(node) => self.compile(node),
            // `\r\n` can also be two of them.
            Node::LineEnd => self.alternatives(&line_ending()),
            Node::Grapheme => {
                self.push(Step::Grapheme);
            }
            Node::CanonicalSet(set) => {
                self.push(Step::CanonicalSet(set.clone()));
            }
            Node::GraphemeBoundary => {
                self.push(Step::GraphemeBoundary);
            }
            Node::Reference { group, case } => {
                self.push(Step::Reference { group: *group, case: *case });
            }
            Node::LastMatch => {
                self.push(Step::LastMatch);
            }
            Node::Start { multiline, unix } => {
                self.push(Step::Start { multiline: *multiline, unix: *unix });
            }
            Node::End { multiline, unix } => {
                self.push(Step::End { multiline: *multiline, unix: *unix });
            }
            Node::InputEnd => {
                self.push(Step::InputEnd);
            }
            Node::WordBoundary { negate, unicode } => {
                self.push(Step::WordBoundary { negate: *negate, unicode: *unicode });
            }
        }
    }

    fn atomic(&mut self, body: impl FnOnce(&mut Program)) {
        let at = self.push(Step::Accept);
        body(self);
        self.push(Step::Accept);
        self.steps[at] = Step::Atomic { next: self.steps.len(), reaches: false };
    }

    fn alternatives(&mut self, all: &[Node]) {
        let fork = self.push(Step::Fork(Vec::new()));
        let mut targets = Vec::new();
        let mut jumps = Vec::new();
        for node in all {
            targets.push(self.steps.len());
            self.compile(node);
            jumps.push(self.push(Step::Jump(0)));
        }
        self.steps[fork] = Step::Fork(targets);
        let end = self.steps.len();
        for jump in jumps {
            self.steps[jump] = Step::Jump(end);
        }
    }

    fn repeat(&mut self, node: &Node, min: u32, max: u32, kind: Kind) {
        let mut inner = node;
        while let Node::Group(node) = inner {
            inner = node;
        }
        if let Node::Set(set) = inner {
            self.push(Step::SetRepeat { set: set.clone(), min, max, kind });
            return;
        }
        if kind == Kind::Possessive {
            return self.atomic(|p| p.rounds(node, min, max, kind));
        }
        self.rounds(node, min, max, kind);
    }

    /// A round of a group that is always as long. `(..)?` is no repeat in Java.
    fn fixed_rounds(&mut self, node: &Node, min: u32, max: u32, kind: Kind) -> bool {
        let (group, inner) = match node {
            Node::Capture(inner, group) => (Some(*group), &**inner),
            Node::Group(inner) => (None, &**inner),
            _ => return false,
        };
        if kind == Kind::Possessive || (min, max) == (0, 1) || !Width::of(node).is_fixed {
            return false;
        }
        let at = self.push(Step::Accept);
        self.depth += 1;
        self.compile(inner);
        self.depth -= 1;
        self.push(Step::Accept);
        self.steps[at] = Step::Rounds { group, min, max, lazy: kind == Kind::Lazy, next: self.steps.len() };
        true
    }

    fn rounds(&mut self, node: &Node, min: u32, max: u32, kind: Kind) {
        if self.fixed_rounds(node, min, max, kind) {
            return;
        }
        let is_possessive = kind == Kind::Possessive;
        let slot = self.loops;
        self.loops += 1;
        self.push(Step::LoopStart(slot));
        let jump = self.push(Step::Jump(0));
        let body = self.steps.len();
        self.depth += 1;
        let is_group = matches!(node, Node::Capture(..) | Node::Group(_));
        let is_apart = is_possessive || !is_group;
        if is_apart && (is_possessive || has_line_end(node)) {
            self.atomic(|p| p.compile(node));
        } else {
            self.compile(node);
        }
        self.depth -= 1;
        if is_apart {
            self.push(Step::Reached);
        }
        self.steps[jump] = Step::Jump(self.steps.len());
        let lazy = kind == Kind::Lazy;
        let remembers = !lazy && max == UNLIMITED && self.depth == 0 && !self.has_references;
        self.push(Step::Loop(Loop { slot, min, max, lazy, body, is_apart, remembers }));
    }
}

/// How often a loop has run, and where its last round started.
#[derive(Clone, Copy, Default)]
struct Round {
    count: u32,
    start: usize,
}

enum Frame {
    /// Another way to continue.
    Branch { step: usize, at: usize },
    /// A greedy repeat that can give back characters, down to `least`.
    Shorten { step: usize, at: usize, least: usize },
    /// A lazy repeat that can take more.
    Lengthen { step: usize, at: usize, left: u32 },
    /// The way out of a loop whose next round failed.
    Leave { step: usize, at: usize, slot: usize },
    /// `Rounds` with fewer rounds, and what its group is then.
    Fewer { step: usize, at: usize, held: Option<(usize, usize)> },
    /// Lazy `Rounds` that can take more.
    More { step: usize, at: usize, count: u32 },
    /// A lazy loop that can go round again.
    Again { step: usize, at: usize, slot: usize, round: Round },
    RestoreCapture { group: usize, old: Option<(usize, usize)> },
    RestoreStart { group: usize, old: usize },
    RestoreRound { slot: usize, old: Round },
}

pub struct Run<'a> {
    program: &'a Program,
    /// As `units::cells` gives it.
    text: &'a [char],
    /// How many steps are left.
    left: u64,
    captures: Captures,
    starts: Vec<usize>,
    rounds: Vec<Round>,
    stack: Vec<Frame>,
    /// Loops and positions where another round is known to fail.
    failed: HashSet<(usize, usize)>,
    /// Where the last match ended.
    last: Option<usize>,
    /// What `\b{g}` takes for that: Java also keeps there how far a part of the pattern has come.
    reached: usize,
    /// The same for `\G`, or where the search began if there was none.
    last_match: usize,
}

/// Where the outermost match, or a lookbehind, must end.
type End = Option<usize>;

impl<'a> Run<'a> {
    pub fn new(program: &'a Program, text: &'a [char], steps: u64) -> Run<'a> {
        Run {
            program,
            text,
            left: steps,
            captures: vec![None; program.groups],
            starts: vec![0; program.groups],
            rounds: vec![Round::default(); program.loops],
            stack: Vec::new(),
            failed: HashSet::new(),
            last: None,
            reached: 0,
            last_match: 0,
        }
    }

    pub fn search(&mut self, from: usize) -> Result<Option<Captures>, Error> {
        self.failed.clear();
        let last = if self.program.anchored { 0 } else { self.text.len() };
        self.last_match = self.last.unwrap_or(from);
        self.captures.fill(None);
        let mut at = from;
        while at <= last {
            if let Some(found) = self.match_at(at, false)? {
                self.last = found[0].map(|f| f.1);
                self.reached = self.last.unwrap_or(0);
                return Ok(Some(found));
            }
            at += if self.program.by_characters && at < last { width(self.text, at) } else { 1 };
        }
        Ok(None)
    }

    /// Matches from `at`; `whole` requires the match to reach the end of the text.
    pub fn match_at(&mut self, at: usize, whole: bool) -> Result<Option<Captures>, Error> {
        self.stack.clear();
        let end = self.run(0, at, whole.then_some(self.text.len()))?;
        Ok(end.map(|end| {
            let mut found = std::mem::replace(&mut self.captures, vec![None; self.program.groups]);
            found[0] = Some((at, end));
            found
        }))
    }

    /// Every step costs one, and one for each character that it looks at.
    fn spend(&mut self, steps: usize) -> Result<(), Error> {
        crate::budget::look();
        self.left = self.left.checked_sub(steps as u64).ok_or(Error::Timeout)?;
        Ok(())
    }

    fn set_capture(&mut self, group: usize, value: Option<(usize, usize)>) {
        let old = std::mem::replace(&mut self.captures[group], value);
        push(&mut self.stack, Frame::RestoreCapture { group, old });
    }

    fn set_round(&mut self, slot: usize, round: Round) {
        let old = std::mem::replace(&mut self.rounds[slot], round);
        push(&mut self.stack, Frame::RestoreRound { slot, old });
    }

    /// Undoes changes back to the last choice above `base`, and gives where to continue.
    fn backtrack(&mut self, base: usize) -> Result<Option<(usize, usize)>, Error> {
        self.spend(1)?;
        while self.stack.len() > base {
            match self.stack.pop() {
                Some(Frame::Branch { step, at }) => return Ok(Some((step, at))),
                Some(Frame::Shorten { step, at, least }) => {
                    // The match may have begun in the middle of a character.
                    let at = (at - width_before(self.text, at)).max(least);
                    if at > least {
                        push(&mut self.stack, Frame::Shorten { step, at, least });
                    }
                    return Ok(Some((step, at)));
                }
                Some(Frame::Lengthen { step, at, left }) => {
                    let Step::SetRepeat { set, .. } = &self.program.steps[step] else { continue };
                    if self.text.get(at).is_some_and(|c| set.has(*c)) {
                        let at = at + width(self.text, at);
                        self.reached = at;
                        if left > 1 {
                            push(&mut self.stack, Frame::Lengthen { step, at, left: left - 1 });
                        }
                        return Ok(Some((step + 1, at)));
                    }
                }
                Some(Frame::Fewer { step, at, held }) => {
                    return Ok(Some((self.hold(step, held), at)));
                }
                Some(Frame::More { step, at, count }) => {
                    if let Some(at) = self.one_more(step, at, count)? {
                        return Ok(Some((self.next_of(step), at)));
                    }
                }
                Some(Frame::Leave { step, at, slot }) => {
                    crate::budget::look_for_table::<(usize, usize)>(self.failed.len(), self.failed.capacity());
                    self.failed.insert((slot, at));
                    return Ok(Some((step, at)));
                }
                Some(Frame::Again { step, at, slot, round }) => {
                    self.set_round(slot, round);
                    return Ok(Some((step, at)));
                }
                Some(Frame::RestoreCapture { group, old }) => self.captures[group] = old,
                Some(Frame::RestoreStart { group, old }) => self.starts[group] = old,
                Some(Frame::RestoreRound { slot, old }) => self.rounds[slot] = old,
                None => break,
            }
        }
        Ok(None)
    }

    /// Runs from `step` to its `Accept`, and gives where the match ended. On failure every change is
    /// undone; on success the choices that could change the outcome are still on the stack.
    fn run(&mut self, step: usize, at: usize, end: End) -> Result<Option<usize>, Error> {
        let base = self.stack.len();
        let (mut step, mut at) = (step, at);
        loop {
            let next = self.advance(step, at, end)?;
            match next {
                Next::Done => return Ok(Some(at)),
                Next::Go(s, a) => (step, at) = (s, a),
                Next::Fail => match self.backtrack(base)? {
                    Some(choice) => (step, at) = choice,
                    None => return Ok(None),
                },
            }
        }
    }

    /// Runs a separate match, whose choices are then settled. As in Java, its groups keep what they have, also if the search goes on
    /// at another place.
    fn inner(&mut self, step: usize, at: usize, end: End) -> Result<Option<usize>, Error> {
        let base = self.stack.len();
        let found = self.run(step, at, end)?;
        let settled: Vec<Frame> = self.stack.drain(base..).collect();
        crate::budget::extend(&mut self.stack, settled.into_iter().filter(|f| {
            matches!(
                f,
                Frame::RestoreStart { .. } | Frame::RestoreRound { .. }
            )
        }));
        Ok(found)
    }

    fn undo(&mut self, base: usize) -> Result<(), Error> {
        while self.backtrack(base)?.is_some() {}
        Ok(())
    }

    fn advance(&mut self, step: usize, at: usize, end: End) -> Result<Next, Error> {
        self.spend(1)?;
        let text = self.text;
        let go = |ok: bool| if ok { Next::Go(step + 1, at) } else { Next::Fail };
        let program = self.program;
        Ok(match &program.steps[step] {
            Step::Accept if end.is_none_or(|e| e == at) => Next::Done,
            Step::Accept => Next::Fail,
            Step::Set(set) => match text.get(at) {
                Some(c) if set.has(*c) => Next::Go(step + 1, at + width(text, at)),
                _ => Next::Fail,
            },
            Step::SetRepeat { set, min, max, kind } => {
                self.repeat(step, at, set, *min, *max, *kind)?
            }
            Step::Fork(targets) => {
                for target in targets[1..].iter().rev() {
                    push(&mut self.stack, Frame::Branch { step: *target, at });
                }
                Next::Go(targets[0], at)
            }
            Step::Jump(target) => Next::Go(*target, at),
            Step::SaveStart(group) => {
                let old = std::mem::replace(&mut self.starts[*group], at);
                push(&mut self.stack, Frame::RestoreStart { group: *group, old });
                go(true)
            }
            Step::SaveEnd(group) => {
                self.set_capture(*group, Some((self.starts[*group], at)));
                go(true)
            }
            Step::LoopStart(slot) => {
                self.set_round(*slot, Round::default());
                go(true)
            }
            Step::Loop(l) => {
                self.round(step, at, l)
            }
            Step::Rounds { .. } => self.fixed_rounds(step, at)?,
            Step::Look { behind, negate, next } => {
                let base = self.stack.len();
                let found = self.look(step + 1, at, *behind)?;
                if *negate {
                    self.undo(base)?;
                }
                if found != *negate { Next::Go(*next, at) } else { Next::Fail }
            }
            Step::Atomic { next, reaches } => match self.inner(step + 1, at, None)? {
                Some(at) => {
                    if *reaches {
                        self.reached = at;
                    }
                    Next::Go(*next, at)
                }
                None => Next::Fail,
            },
            Step::Grapheme if at < text.len() => {
                let end = next_grapheme(text, at);
                self.spend(end - at)?;
                Next::Go(step + 1, end)
            }
            Step::Grapheme => Next::Fail,
            Step::CanonicalSet(set) => {
                let mut ends = canonical_ends(text, at, set);
                self.spend(ends.len())?;
                let Some(first) = ends.pop() else { return Ok(Next::Fail) };
                crate::budget::extend(&mut self.stack, ends.into_iter().map(|at| Frame::Branch { step: step + 1, at }));
                Next::Go(step + 1, first)
            }
            Step::Reached => {
                self.reached = at;
                go(true)
            }
            // Java does not begin to look at the character before this place, but where the last match ended.
            Step::GraphemeBoundary => {
                let last = self.reached;
                let is_inside = at > 0 && at < text.len() && (width_before(text, at + 1) == 2 || last >= text.len() || next_grapheme(text, last) > at);
                go(!is_inside)
            }
            Step::LastMatch => go(at == self.last_match),
            Step::Reference { group, case } => {
                let Some((start, end)) = self.captures.get(*group).copied().flatten() else { return Ok(Next::Fail) };
                let wanted = &text[start..end];
                self.spend(wanted.len())?;
                let same = |a: &char, b: &char| {
                    a == b
                        || match case {
                            Case::Differs => false,
                            Case::IgnoredInAscii => a.eq_ignore_ascii_case(b),
                            Case::Ignored => fold(*a) == fold(*b),
                        }
                };
                match text.get(at..at + wanted.len()) {
                    Some(found) if found.iter().zip(wanted).all(|(a, b)| same(a, b)) => {
                        Next::Go(step + 1, at + wanted.len())
                    }
                    _ => Next::Fail,
                }
            }
            // Java does not match a multiline ^ at the very end of the text.
            Step::Start { multiline: true, unix: true } => go(at < text.len() && (at == 0 || text[at - 1] == '\n')),
            Step::Start { multiline: true, .. } => {
                go(at < text.len() && (at == 0 || is_line_end(text[at - 1]) && !splits_line_end(text, at)))
            }
            Step::Start { .. } => go(at == 0),
            Step::End { multiline, unix: true } => {
                go(at == text.len() || text[at] == '\n' && (*multiline || at + 1 == text.len()))
            }
            Step::End { multiline, .. } => {
                let line_end = text.get(at).is_some_and(|c| is_line_end(*c));
                let line = *multiline && line_end && !splits_line_end(text, at);
                go(line || before_final_line_end(text, at))
            }
            Step::InputEnd => go(at == text.len()),
            Step::WordBoundary { negate, unicode } => {
                let is_word = |c: char| {
                    if *unicode { is_unicode_word(c) } else { c == '_' || is_letter_or_digit(c) }
                };
                let is_mark = |c: char| !c.is_ascii() && category("Mn").is_some_and(|t| t.has(c));
                // A mark belongs to the letter that it follows.
                let word = |i: Option<usize>| {
                    let Some((i, c)) = i.and_then(|i| Some((i, *text.get(i)?))) else { return false };
                    is_word(c)
                        || is_mark(c) && text[..i].iter().rev().find(|c| !is_mark(**c)).is_some_and(|c| is_letter_or_digit(*c))
                };
                let before = match width_before(text, at) {
                    2 => is_word(text[at - 2]),
                    // In the middle of a character there is only its first half.
                    _ => at.checked_sub(1).is_some_and(|i| width(text, i) == 1 && word(Some(i))),
                };
                go((before != word(Some(at))) != *negate)
            }
        })
    }

    fn next_of(&self, step: usize) -> usize {
        let Step::Rounds { next, .. } = &self.program.steps[step] else { return step + 1 };
        *next
    }

    /// Sets the group of `Rounds`, and gives the step after it.
    fn hold(&mut self, step: usize, held: Option<(usize, usize)>) -> usize {
        if let Step::Rounds { group: Some(group), .. } = &self.program.steps[step] {
            self.set_capture(*group, held);
        }
        self.next_of(step)
    }

    /// One round of `Rounds`.
    fn one_round(&mut self, step: usize, at: usize) -> Result<Option<usize>, Error> {
        let end = self.inner(step + 1, at, None)?;
        self.reached = end.unwrap_or(self.reached);
        Ok(end)
    }

    fn one_more(&mut self, step: usize, at: usize, count: u32) -> Result<Option<usize>, Error> {
        let Step::Rounds { max, .. } = &self.program.steps[step] else { return Ok(None) };
        if count >= *max {
            return Ok(None);
        }
        let Some(end) = self.one_round(step, at)?.filter(|end| *end != at) else { return Ok(None) };
        self.hold(step, Some((at, end)));
        push(&mut self.stack, Frame::More { step, at: end, count: count + 1 });
        Ok(Some(end))
    }

    fn fixed_rounds(&mut self, step: usize, mut at: usize) -> Result<Next, Error> {
        let Step::Rounds { group, min, max, lazy, next } = &self.program.steps[step] else { return Ok(Next::Fail) };
        let mut was_empty = false;
        for _ in 0..*min {
            let Some(end) = self.one_round(step, at)? else { return Ok(Next::Fail) };
            self.hold(step, Some((at, end)));
            // All the others are the same. The second need not be, as `\b{g}` looks at where the first ended.
            if end == at && was_empty {
                break;
            }
            was_empty = end == at;
            at = end;
        }
        if *lazy {
            push(&mut self.stack, Frame::More { step, at, count: *min });
            return Ok(Next::Go(*next, at));
        }
        let mut held = group.and_then(|g| self.captures[g]);
        let mut found = Vec::new();
        let mut count = *min;
        // What Java tries after a round of another length has failed comes before the rest.
        let mut runs = Vec::new();
        loop {
            let (begin, before) = (at, held);
            let mut length = None;
            while count < *max {
                let Some(end) = self.one_round(step, at)? else { break };
                if end == at || length.is_some_and(|l| l != end - at) {
                    break;
                }
                length = Some(end - at);
                held = Some((at, end));
                at = end;
                count += 1;
            }
            let goes_on = length.is_some() && count < *max && self.one_round(step, at)?.is_some_and(|end| end != at);
            push(&mut runs, (begin, before, at, length.unwrap_or(0)));
            if !goes_on {
                break;
            }
        }
        for (begin, before, mut end, length) in runs.into_iter().rev() {
            while end > begin {
                // Java counts back from the end, also where the round before was of another length.
                push(&mut found, (end, Some((end.saturating_sub(length), end))));
                end -= length;
            }
            push(&mut found, (begin, before));
        }
        self.spend(found.len())?;
        let mut tries = found.into_iter();
        let Some((first, group)) = tries.next() else { return Ok(Next::Fail) };
        crate::budget::extend(&mut self.stack, tries.rev().map(|(at, held)| Frame::Fewer { step, at, held }));
        self.hold(step, group);
        Ok(Next::Go(*next, first))
    }

    fn look(&mut self, step: usize, at: usize, behind: Option<Behind>) -> Result<bool, Error> {
        let Some(Behind { min, max, by_characters }) = behind else {
            let end = self.inner(step, at, None)?;
            self.reached = end.unwrap_or(self.reached);
            return Ok(end.is_some());
        };
        if by_characters {
            return self.look_behind_by_characters(step, at, min, max);
        }
        let place = i32::try_from(at).unwrap_or(i32::MAX);
        let first = place.wrapping_sub(max).max(0);
        for from in (first..=place.wrapping_sub(min)).rev() {
            if self.inner(step, from as usize, Some(at))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn look_behind_by_characters(&mut self, step: usize, at: usize, min: i32, max: i32) -> Result<bool, Error> {
        let first = at.saturating_sub(units_of(self.text, at, max.wrapping_neg()));
        let Some(mut from) = at.checked_sub(units_of(self.text, at, min.wrapping_neg())) else { return Ok(false) };
        while from >= first {
            if self.inner(step, from, Some(at))?.is_some() {
                return Ok(true);
            }
            if from == first {
                break;
            }
            from -= width_before(self.text, from);
        }
        Ok(false)
    }

    fn repeat(&mut self, step: usize, at: usize, set: &Class, min: u32, max: u32, kind: Kind) -> Result<Next, Error> {
        let (mut end, mut least, mut taken) = (at, at, 0);
        let most = if kind == Kind::Lazy { min } else { max };
        while taken < most && self.text.get(end).is_some_and(|c| set.has(*c)) {
            end += width(self.text, end);
            taken += 1;
            if taken == min {
                least = end;
            }
        }
        self.spend(end - at)?;
        if taken > 0 && (kind != Kind::Greedy || max != UNLIMITED) {
            self.reached = end;
        }
        if taken < min {
            return Ok(Next::Fail);
        }
        match kind {
            Kind::Greedy if end > least => {
                push(&mut self.stack, Frame::Shorten { step: step + 1, at: end, least });
            }
            Kind::Lazy if max > min => {
                let left = if max == UNLIMITED { UNLIMITED } else { max - min };
                push(&mut self.stack, Frame::Lengthen { step, at: end, left });
            }
            _ => {}
        }
        Ok(Next::Go(step + 1, end))
    }

    /// Decides whether a loop goes round again. As in Java, a round that matched nothing is the last, even if the minimum has not
    /// been reached; if each round is matched for itself, it does not count beyond that.
    fn round(&mut self, step: usize, at: usize, l: &Loop) -> Next {
        let Round { count, start } = self.rounds[l.slot];
        let is_empty = count > 0 && at <= start;
        if is_empty && l.is_apart && !l.lazy && count > l.min {
            return Next::Fail;
        }
        if is_empty && !(l.is_apart && count < l.min) || count >= l.max {
            return Next::Go(step + 1, at);
        }
        let again = Round { count: count + 1, start: at };
        if count < l.min {
            self.set_round(l.slot, again);
            return Next::Go(l.body, at);
        }
        if l.lazy {
            push(&mut self.stack, Frame::Again { step: l.body, at, slot: l.slot, round: again });
            return Next::Go(step + 1, at);
        }
        if l.remembers {
            if self.failed.contains(&(l.slot, at)) {
                return Next::Go(step + 1, at);
            }
            push(&mut self.stack, Frame::Leave { step: step + 1, at, slot: l.slot });
        } else {
            push(&mut self.stack, Frame::Branch { step: step + 1, at });
        }
        self.set_round(l.slot, again);
        Next::Go(l.body, at)
    }
}

enum Next {
    Go(usize, usize),
    Fail,
    Done,
}

/// `Pattern.countChars`: how many units so many characters from here on have, or before here for less than none.
fn units_of(text: &[char], at: usize, count: i32) -> usize {
    let mut end = at;
    for _ in 0..count {
        if end >= text.len() {
            break;
        }
        end += width(text, end);
    }
    let mut start = at;
    for _ in 0..count.wrapping_neg() {
        if start == 0 {
            break;
        }
        start -= width_before(text, start);
    }
    end - at + (at - start)
}

/// `Grapheme.nextBoundary`
fn next_grapheme(text: &[char], from: usize) -> usize {
    const JOINER: usize = 5;
    const FLAG: usize = 6;
    const PICTURE: usize = 14;
    let mut at = from + width(text, from);
    let mut before = characters::grapheme(text[from]);
    let is_picture = before == PICTURE;
    let mut flags = usize::from(before == FLAG);
    while at < text.len() {
        let next = characters::grapheme(text[at]);
        let joins = is_picture && (before, next) == (JOINER, PICTURE) || flags % 2 == 1 && (before, next) == (FLAG, FLAG);
        if !joins && is_grapheme_boundary(before, next) {
            break;
        }
        flags += usize::from(next == FLAG);
        before = next;
        at += width(text, at);
    }
    at
}

/// Where something that `set` has can end, the nearest first: a character on its own, or several that are one in another form.
fn canonical_ends(text: &[char], at: usize, set: &Class) -> Vec<usize> {
    if at >= text.len() {
        return Vec::new();
    }
    let (first, mut end) = (at + width(text, at), next_grapheme(text, at));
    if end == first {
        return if set.has(text[at]) { vec![end] } else { Vec::new() };
    }
    let mut ends = Vec::new();
    while end > first {
        let mut part = String::new();
        crate::units::push(&mut part, &text[at..end]);
        let mut whole = part.nfc();
        if whole.next().is_some_and(|c| set.has(c)) && whole.next().is_none() {
            push(&mut ends, end);
        }
        end -= width_before(text, end);
    }
    ends.reverse();
    ends
}

/// Whether two kinds of `characters::grapheme` are apart.
fn is_grapheme_boundary(before: usize, next: usize) -> bool {
    match (before, next) {
        (1, 2) => false,
        (1..=3, _) | (_, 1..=3) => true,
        // What extends another, the joiner and marks with a space of their own; and what stands before others.
        (_, 4 | 5 | 8) | (7, _) => false,
        // Korean syllables.
        (9, 9 | 10 | 12 | 13) | (10 | 12, 10 | 11) | (11 | 13, 11) => false,
        _ => true,
    }
}

fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Whether `at` is between the characters of `\r\n`.
fn splits_line_end(text: &[char], at: usize) -> bool {
    at > 0 && text[at - 1] == '\r' && text.get(at) == Some(&'\n')
}

fn before_final_line_end(text: &[char], at: usize) -> bool {
    match &text[at..] {
        [] => true,
        ['\r', '\n'] => true,
        ['\n'] => !splits_line_end(text, at),
        [c] => is_line_end(*c),
        _ => false,
    }
}
