//! Regular expressions of Find (#49, #55) over the searched form of a page.
//!
//! A hit is the leftmost match, by the priority of the pattern as the `regex` crate has it, among
//! the matches that are **allowed**: it has a character that is not a space and, with *Whole
//! words*, no character of a word right before or right after it. The engine of `regex` knows
//! nothing about these rules, so it only goes first: a match of it that is allowed is the hit.
//! Otherwise a small PikeVM over the NFA of `regex-automata` looks for the next hit with the rules
//! inside the matching, in one pass over the text (O(length x states)). The word rule is the one of
//! the program ([`in_word`]), which is not the `\w` of the crate's word boundaries.

use std::time::Instant;

use regex_automata::nfa::thompson::{self, NFA, State, WhichCaptures};
use regex_automata::util::primitives::StateID;
use regex_automata::util::syntax;

use super::text::{LINE_HYPHEN, in_word};

/// The size limit the `regex` crate puts on a compiled pattern by default.
const SIZE_LIMIT: usize = 10 * (1 << 20);
/// The VM looks at the clock after this much work (positions and states visited).
const CLOCK_EVERY: u64 = 16_384;

/// A compiled regular expression: the engine of `regex` and the NFA of the same pattern.
#[derive(Debug)]
pub struct Scanner {
    regex: regex::Regex,
    nfa: NFA,
}

/// The hits of one text, as ranges of its elements.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ranges {
    pub found: Vec<(usize, usize)>,
    /// The deadline passed: the text was searched only in part.
    pub cut: bool,
    /// Positions and states the VM visited (0 when the engine of `regex` did all the work).
    pub steps: u64,
}

impl Scanner {
    /// Fails for the patterns the `regex` crate refuses, with its error.
    pub fn new(pattern: &str, case_insensitive: bool) -> Result<Self, regex::Error> {
        let regex = regex::RegexBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .size_limit(SIZE_LIMIT)
            .build()?;
        let nfa = thompson::Compiler::new()
            .configure(
                thompson::Config::new()
                    .utf8(true)
                    .which_captures(WhichCaptures::None)
                    .nfa_size_limit(Some(SIZE_LIMIT)),
            )
            .syntax(syntax::Config::new().case_insensitive(case_insensitive))
            .build(pattern)
            .map_err(|e| match e.size_limit() {
                Some(limit) => regex::Error::CompiledTooBig(limit),
                None => regex::Error::Syntax(e.to_string()),
            })?;
        Ok(Self { regex, nfa })
    }

    /// The hits in `hay` (the searched form of a page, see `text::haystack`); they do not overlap.
    /// Stops at `deadline`, keeping what was found.
    pub fn ranges(&self, hay: &[(char, usize)], whole_words: bool, deadline: Instant) -> Ranges {
        let mut text = String::with_capacity(hay.len());
        // The byte where every element of `hay` starts (letters such as `č` take more than one).
        let mut starts = Vec::with_capacity(hay.len() + 1);
        for &(c, _) in hay {
            starts.push(text.len());
            text.push(if c == LINE_HYPHEN { '-' } else { c });
        }
        starts.push(text.len());
        let element = |byte: usize| starts.partition_point(|&s| s < byte);
        let mut out = Ranges::default();
        // Built when the VM is needed for the first time.
        let mut vm: Option<Vm> = None;
        let mut at = 0;
        while let Some(m) = self.regex.find_at(&text, at) {
            let (from, to) = (element(m.start()), element(m.end()));
            let allowed = hay[from..to].iter().any(|(c, _)| *c != ' ')
                && (!whole_words || (!(from > 0 && in_word(hay, from - 1)) && !in_word(hay, to)));
            let (start, end) = if allowed {
                (m.start(), m.end())
            } else {
                if Instant::now() >= deadline {
                    out.cut = true;
                    break;
                }
                let vm = vm.get_or_insert_with(|| {
                    Vm::new(&self.nfa, &text, places(hay, &starts, whole_words))
                });
                // No match starts before the rejected one, so no allowed match does either.
                match vm.search(m.start(), deadline) {
                    Ok(Some(found)) => found,
                    Ok(None) => break,
                    Err(Stopped) => {
                        out.cut = true;
                        break;
                    }
                }
            };
            out.found.push((element(start), element(end)));
            at = end;
            if Instant::now() >= deadline {
                out.cut = true;
                break;
            }
        }
        out.steps = vm.map_or(0, |vm| vm.steps);
        out
    }
}

/// What the rules say about one byte position of the text.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    /// A hit may start here.
    pub start: bool,
    /// A hit may end here.
    pub end: bool,
    /// The first end of a match from here that has a character that is not a space.
    pub min_end: usize,
}

/// A [`Place`] for every byte of the text and one for its end; nothing is allowed inside a
/// character.
fn places(hay: &[(char, usize)], starts: &[usize], whole_words: bool) -> Vec<Place> {
    let len = starts[hay.len()];
    let nothing = Place {
        start: false,
        end: false,
        min_end: usize::MAX,
    };
    let mut places = vec![nothing; len + 1];
    let mut min_end = usize::MAX;
    for i in (0..=hay.len()).rev() {
        if hay.get(i).is_some_and(|(c, _)| *c != ' ') {
            min_end = starts[i + 1];
        }
        places[starts[i]] = Place {
            start: !whole_words || i == 0 || !in_word(hay, i - 1),
            end: !whole_words || !in_word(hay, i),
            min_end,
        };
    }
    places
}

/// The deadline passed inside the VM.
#[derive(Debug)]
pub(super) struct Stopped;

/// A set of NFA states that is emptied in constant time.
struct SparseSet {
    dense: Vec<StateID>,
    sparse: Vec<usize>,
}

impl SparseSet {
    fn new(states: usize) -> Self {
        Self {
            dense: Vec::with_capacity(states),
            sparse: vec![0; states],
        }
    }

    /// False when the state is in the set already.
    fn insert(&mut self, id: StateID) -> bool {
        let slot = self.sparse[id.as_usize()];
        if self.dense.get(slot) == Some(&id) {
            return false;
        }
        self.sparse[id.as_usize()] = self.dense.len();
        self.dense.push(id);
        true
    }

    fn clear(&mut self) {
        self.dense.clear();
    }
}

/// The threads at one position, in the order of priority.
struct Threads {
    /// Every state reached here, so that only the first thread in it goes on.
    seen: SparseSet,
    /// (a state that reads a byte or matches, where the thread started).
    list: Vec<(StateID, usize)>,
}

impl Threads {
    fn new(states: usize) -> Self {
        Self {
            seen: SparseSet::new(states),
            list: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.seen.clear();
        self.list.clear();
    }
}

/// The PikeVM. Only the first thread in a state is kept, which is right for the rules too: whether
/// an end is allowed does not depend on the thread, and the thread with the higher priority never
/// starts later (new starts are added behind the old ones), so when a later start has a character
/// that is not a space before some end, the earlier one has it too.
pub(super) struct Vm<'a> {
    nfa: &'a NFA,
    text: &'a [u8],
    places: Vec<Place>,
    current: Threads,
    next: Threads,
    /// The stack of the epsilon closure.
    stack: Vec<StateID>,
    pub steps: u64,
}

impl<'a> Vm<'a> {
    pub(super) fn new(nfa: &'a NFA, text: &'a str, places: Vec<Place>) -> Self {
        let states = nfa.states().len();
        Self {
            nfa,
            text: text.as_bytes(),
            places,
            current: Threads::new(states),
            next: Threads::new(states),
            stack: Vec::new(),
            steps: 0,
        }
    }

    /// The first allowed match that starts at byte `from` or later, as a byte range.
    pub(super) fn search(
        &mut self,
        from: usize,
        deadline: Instant,
    ) -> Result<Option<(usize, usize)>, Stopped> {
        self.current.clear();
        let mut found = None;
        let mut at = from;
        let mut clock = self.steps + CLOCK_EVERY;
        loop {
            if self.steps >= clock {
                if Instant::now() >= deadline {
                    return Err(Stopped);
                }
                clock = self.steps + CLOCK_EVERY;
            }
            self.steps += 1;
            // A new start has the lowest priority.
            if found.is_none() && self.places[at].start {
                let start = self.nfa.start_anchored();
                closure(
                    self.nfa,
                    self.text,
                    &mut self.stack,
                    &mut self.current,
                    &mut self.steps,
                    (start, at),
                    at,
                );
            }
            if self.current.list.is_empty() && (found.is_some() || at == self.text.len()) {
                break;
            }
            self.next.clear();
            let byte = self.text.get(at).copied();
            for &(id, start) in &self.current.list {
                self.steps += 1;
                let to = match self.nfa.state(id) {
                    State::ByteRange { trans } => {
                        byte.filter(|&b| trans.matches_byte(b)).map(|_| trans.next)
                    }
                    State::Sparse(s) => byte.and_then(|b| s.matches_byte(b)),
                    State::Dense(d) => byte.and_then(|b| d.matches_byte(b)),
                    State::Match { .. } => {
                        let place = self.places[at];
                        if place.end && at >= self.places[start].min_end {
                            // The threads behind this one have a lower priority: they are dropped.
                            // Those before it go on and may still give a match that wins.
                            found = Some((start, at));
                            break;
                        }
                        None
                    }
                    // The epsilon states are not in the list.
                    _ => None,
                };
                if let Some(to) = to {
                    closure(
                        self.nfa,
                        self.text,
                        &mut self.stack,
                        &mut self.next,
                        &mut self.steps,
                        (to, start),
                        at + 1,
                    );
                }
            }
            if at == self.text.len() {
                break;
            }
            std::mem::swap(&mut self.current, &mut self.next);
            at += 1;
        }
        Ok(found)
    }
}

/// Adds to `threads` the states that the thread `(state, start)` reaches at byte `at` without
/// reading, the preferred ones first.
fn closure(
    nfa: &NFA,
    text: &[u8],
    stack: &mut Vec<StateID>,
    threads: &mut Threads,
    steps: &mut u64,
    (state, start): (StateID, usize),
    at: usize,
) {
    stack.push(state);
    // The stack gives the last one first: alternatives are pushed from the least preferred one.
    while let Some(id) = stack.pop() {
        if !threads.seen.insert(id) {
            continue;
        }
        *steps += 1;
        match nfa.state(id) {
            State::Look { look, next } => {
                if nfa.look_matcher().matches(*look, text, at) {
                    stack.push(*next);
                }
            }
            State::Union { alternates } => stack.extend(alternates.iter().rev()),
            State::BinaryUnion { alt1, alt2 } => stack.extend([*alt2, *alt1]),
            State::Capture { next, .. } => stack.push(*next),
            State::Fail => {}
            State::ByteRange { .. } | State::Sparse(_) | State::Dense(_) | State::Match { .. } => {
                threads.list.push((id, start))
            }
        }
    }
}

#[cfg(test)]
#[path = "regex_scan_tests.rs"]
mod tests;
