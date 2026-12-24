//! Runs a parsed pattern. Choices to come back to are kept on an explicit stack, so long input
//! cannot overflow the call stack.

use super::parser::{Case, Class, Kind, Node, UNLIMITED, fold, is_unicode_word};
use super::{Captures, Error};
use crate::characters::{category, is_letter_or_digit};
use std::collections::HashSet;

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
    /// Runs the steps after this one as a separate match ending at `Accept`.
    Look { behind: Option<(i32, i32)>, negate: bool, next: usize },
    Atomic { next: usize },
    Accept,
    Reference { group: usize, case: Case },
    LastMatch,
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

impl Program {
    pub fn new(node: &Node, groups: usize) -> Program {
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
            has_references: has_references(node),
            depth: 0,
        };
        program.compile(node);
        program.steps.push(Step::Accept);
        program
    }

    fn push(&mut self, step: Step) -> usize {
        self.steps.push(step);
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
            Node::Atomic(node) => self.atomic(|p| p.compile(node)),
            Node::Group(node) => self.compile(node),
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
        self.steps[at] = Step::Atomic { next: self.steps.len() };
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
            return self.atomic(|p| p.repeat(node, min, max, Kind::Greedy));
        }
        let slot = self.loops;
        self.loops += 1;
        self.push(Step::LoopStart(slot));
        let jump = self.push(Step::Jump(0));
        let body = self.steps.len();
        self.depth += 1;
        self.compile(node);
        self.depth -= 1;
        self.steps[jump] = Step::Jump(self.steps.len());
        let lazy = kind == Kind::Lazy;
        let remembers = !lazy && max == UNLIMITED && self.depth == 0 && !self.has_references;
        self.push(Step::Loop(Loop { slot, min, max, lazy, body, remembers }));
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
    /// A lazy loop that can go round again.
    Again { step: usize, at: usize, slot: usize, round: Round },
    RestoreCapture { group: usize, old: Option<(usize, usize)> },
    RestoreStart { group: usize, old: usize },
    RestoreRound { slot: usize, old: Round },
}

pub struct Run<'a> {
    program: &'a Program,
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
            last_match: 0,
        }
    }

    pub fn search(&mut self, from: usize) -> Result<Option<Captures>, Error> {
        self.failed.clear();
        let last = if self.program.anchored { 0 } else { self.text.len() };
        self.last_match = self.last.unwrap_or(from);
        for at in from..=last {
            if let Some(found) = self.match_at(at, false)? {
                self.last = found[0].map(|f| f.1);
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Matches from `at`; `whole` requires the match to reach the end of the text.
    pub fn match_at(&mut self, at: usize, whole: bool) -> Result<Option<Captures>, Error> {
        self.captures.fill(None);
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
        self.stack.push(Frame::RestoreCapture { group, old });
    }

    fn set_round(&mut self, slot: usize, round: Round) {
        let old = std::mem::replace(&mut self.rounds[slot], round);
        self.stack.push(Frame::RestoreRound { slot, old });
    }

    /// Undoes changes back to the last choice above `base`, and gives where to continue.
    fn backtrack(&mut self, base: usize) -> Result<Option<(usize, usize)>, Error> {
        self.spend(1)?;
        while self.stack.len() > base {
            match self.stack.pop() {
                Some(Frame::Branch { step, at }) => return Ok(Some((step, at))),
                Some(Frame::Shorten { step, at, least }) => {
                    if at - 1 > least {
                        self.stack.push(Frame::Shorten { step, at: at - 1, least });
                    }
                    return Ok(Some((step, at - 1)));
                }
                Some(Frame::Lengthen { step, at, left }) => {
                    let Step::SetRepeat { set, .. } = &self.program.steps[step] else { continue };
                    if self.text.get(at).is_some_and(|c| set.has(*c)) {
                        if left > 1 {
                            self.stack.push(Frame::Lengthen { step, at: at + 1, left: left - 1 });
                        }
                        return Ok(Some((step + 1, at + 1)));
                    }
                }
                Some(Frame::Leave { step, at, slot }) => {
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

    /// Runs a separate match, whose choices are then settled.
    fn inner(&mut self, step: usize, at: usize, end: End) -> Result<Option<usize>, Error> {
        let base = self.stack.len();
        let found = self.run(step, at, end)?;
        let settled: Vec<Frame> = self.stack.drain(base..).collect();
        self.stack.extend(settled.into_iter().filter(|f| {
            matches!(
                f,
                Frame::RestoreCapture { .. } | Frame::RestoreStart { .. } | Frame::RestoreRound { .. }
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
                Some(c) if set.has(*c) => Next::Go(step + 1, at + 1),
                _ => Next::Fail,
            },
            Step::SetRepeat { set, min, max, kind } => {
                self.repeat(step, at, set, *min, *max, *kind)?
            }
            Step::Fork(targets) => {
                for target in targets[1..].iter().rev() {
                    self.stack.push(Frame::Branch { step: *target, at });
                }
                Next::Go(targets[0], at)
            }
            Step::Jump(target) => Next::Go(*target, at),
            Step::SaveStart(group) => {
                let old = std::mem::replace(&mut self.starts[*group], at);
                self.stack.push(Frame::RestoreStart { group: *group, old });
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
            Step::Look { behind, negate, next } => {
                let base = self.stack.len();
                let found = self.look(step + 1, at, *behind)?;
                if *negate {
                    self.undo(base)?;
                }
                if found != *negate { Next::Go(*next, at) } else { Next::Fail }
            }
            Step::Atomic { next } => match self.inner(step + 1, at, None)? {
                Some(at) => Next::Go(*next, at),
                None => Next::Fail,
            },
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
                go((word(at.checked_sub(1)) != word(Some(at))) != *negate)
            }
        })
    }

    fn look(&mut self, step: usize, at: usize, behind: Option<(i32, i32)>) -> Result<bool, Error> {
        let Some((min, max)) = behind else { return Ok(self.inner(step, at, None)?.is_some()) };
        let place = i32::try_from(at).unwrap_or(i32::MAX);
        let first = place.wrapping_sub(max).max(0);
        for from in (first..=place.wrapping_sub(min)).rev() {
            if self.inner(step, from as usize, Some(at))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn repeat(&mut self, step: usize, at: usize, set: &Class, min: u32, max: u32, kind: Kind) -> Result<Next, Error> {
        let take = |limit: u32| {
            let rest = self.text[at..].iter().take(limit as usize);
            rest.take_while(|c| set.has(**c)).count()
        };
        let taken = take(if kind == Kind::Lazy { min } else { max });
        self.spend(taken)?;
        if taken < min as usize {
            return Ok(Next::Fail);
        }
        let end = at + taken;
        let least = at + min as usize;
        match kind {
            Kind::Greedy if end > least => {
                self.stack.push(Frame::Shorten { step: step + 1, at: end, least });
            }
            Kind::Lazy if max > min => {
                let left = if max == UNLIMITED { UNLIMITED } else { max - min };
                self.stack.push(Frame::Lengthen { step, at: end, left });
            }
            _ => {}
        }
        Ok(Next::Go(step + 1, end))
    }

    /// Decides whether a loop goes round again. As in Java, a round that matched nothing is the last,
    /// even if the minimum has not been reached.
    fn round(&mut self, step: usize, at: usize, l: &Loop) -> Next {
        let Round { count, start } = self.rounds[l.slot];
        if count > 0 && at <= start || count >= l.max {
            return Next::Go(step + 1, at);
        }
        let again = Round { count: count + 1, start: at };
        if count < l.min {
            self.set_round(l.slot, again);
            return Next::Go(l.body, at);
        }
        if l.lazy {
            self.stack.push(Frame::Again { step: l.body, at, slot: l.slot, round: again });
            return Next::Go(step + 1, at);
        }
        if l.remembers {
            if self.failed.contains(&(l.slot, at)) {
                return Next::Go(step + 1, at);
            }
            self.stack.push(Frame::Leave { step: step + 1, at, slot: l.slot });
        } else {
            self.stack.push(Frame::Branch { step: step + 1, at });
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
