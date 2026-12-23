use std::time::Duration;

use super::*;

/// Far enough that no test is cut, however slow the machine is.
fn no_hurry() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn hay(text: &str) -> Vec<(char, usize)> {
    text.chars().enumerate().map(|(i, c)| (c, i)).collect()
}

/// A small generator of its own (xorshift), so the tests need no dependency and repeat.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

/// The patterns of the random test, with a backtracking matcher of their own as the reference.
#[derive(Debug)]
enum Node {
    Char(char),
    Any,
    Class(Vec<char>, bool),
    Start,
    End,
    Boundary,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    /// (what, at least, at most one, lazy)
    Repeat(Box<Node>, usize, bool, bool),
}

const LETTERS: [char; 9] = ['a', 'b', 'c', 'č', 'ž', 'A', ' ', '-', '_'];

impl Node {
    fn random(rng: &mut Rng, depth: usize) -> Node {
        match rng.below(if depth == 0 { 6 } else { 10 }) {
            0..=2 => Node::Char(rng.pick(&LETTERS)),
            3 => Node::Any,
            4 => {
                let chars = (0..1 + rng.below(3)).map(|_| rng.pick(&LETTERS)).collect();
                Node::Class(chars, rng.below(3) == 0)
            }
            5 => match rng.below(5) {
                0 => Node::Start,
                1 => Node::End,
                2 => Node::Boundary,
                _ => Node::Char(rng.pick(&LETTERS)),
            },
            6 => Node::Seq(Node::several(rng, depth)),
            7 => Node::Alt(Node::several(rng, depth)),
            _ => {
                let what = Node::random(rng, depth - 1);
                // Repeating what can match nothing has corner cases of its own in every engine.
                if what.can_be_empty() {
                    return what;
                }
                let (min, one) = match rng.below(3) {
                    0 => (0, false),
                    1 => (1, false),
                    _ => (0, true),
                };
                Node::Repeat(Box::new(what), min, one, rng.below(3) == 0)
            }
        }
    }

    fn several(rng: &mut Rng, depth: usize) -> Vec<Node> {
        (0..2 + rng.below(2))
            .map(|_| Node::random(rng, depth - 1))
            .collect()
    }

    fn can_be_empty(&self) -> bool {
        match self {
            Node::Char(_) | Node::Any | Node::Class(..) => false,
            Node::Start | Node::End | Node::Boundary => true,
            Node::Seq(of) => of.iter().all(Node::can_be_empty),
            Node::Alt(of) => of.iter().any(Node::can_be_empty),
            Node::Repeat(what, min, ..) => *min == 0 || what.can_be_empty(),
        }
    }

    fn print(&self, out: &mut String) {
        match self {
            Node::Char(c) => out.push(*c),
            Node::Any => out.push('.'),
            Node::Class(chars, not) => {
                out.push('[');
                if *not {
                    out.push('^');
                }
                for &c in chars {
                    if c == '-' {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push(']');
            }
            Node::Start => out.push('^'),
            Node::End => out.push('$'),
            Node::Boundary => out.push_str(r"\b"),
            Node::Seq(of) => of.iter().for_each(|n| n.print(out)),
            Node::Alt(of) => {
                out.push_str("(?:");
                for (i, n) in of.iter().enumerate() {
                    if i > 0 {
                        out.push('|');
                    }
                    n.print(out);
                }
                out.push(')');
            }
            Node::Repeat(what, min, one, lazy) => {
                out.push_str("(?:");
                what.print(out);
                out.push(')');
                out.push(match (min, one) {
                    (_, true) => '?',
                    (0, false) => '*',
                    _ => '+',
                });
                if *lazy {
                    out.push('?');
                }
            }
        }
    }

    /// Calls `then` with every end of a match from `at`, the preferred ones first, until it says
    /// that it has enough.
    fn ends(
        &self,
        text: &[char],
        at: usize,
        ignore_case: bool,
        then: &mut dyn FnMut(usize) -> bool,
    ) -> bool {
        let same =
            |a: char, b: char| a == b || (ignore_case && a.to_lowercase().eq(b.to_lowercase()));
        let word = |i: usize| {
            text.get(i)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
        };
        match self {
            Node::Char(c) => text.get(at).is_some_and(|&t| same(*c, t)) && then(at + 1),
            Node::Any => at < text.len() && then(at + 1),
            Node::Class(chars, not) => {
                text.get(at)
                    .is_some_and(|&t| chars.iter().any(|&c| same(c, t)) != *not)
                    && then(at + 1)
            }
            Node::Start => at == 0 && then(at),
            Node::End => at == text.len() && then(at),
            Node::Boundary => (at > 0 && word(at - 1)) != word(at) && then(at),
            Node::Seq(of) => sequence(of, text, at, ignore_case, then),
            Node::Alt(of) => of.iter().any(|n| n.ends(text, at, ignore_case, then)),
            Node::Repeat(what, min, one, lazy) => {
                if *min > 0 {
                    return what.ends(text, at, ignore_case, &mut |end| {
                        repeat(what, text, end, ignore_case, false, *lazy, then)
                    });
                }
                repeat(what, text, at, ignore_case, *one, *lazy, then)
            }
        }
    }
}

fn sequence(
    of: &[Node],
    text: &[char],
    at: usize,
    ignore_case: bool,
    then: &mut dyn FnMut(usize) -> bool,
) -> bool {
    match of.split_first() {
        None => then(at),
        Some((first, rest)) => first.ends(text, at, ignore_case, &mut |end| {
            sequence(rest, text, end, ignore_case, then)
        }),
    }
}

/// Zero or more (`one`: at most one) further `what`, which never matches nothing.
fn repeat(
    what: &Node,
    text: &[char],
    at: usize,
    ignore_case: bool,
    one: bool,
    lazy: bool,
    then: &mut dyn FnMut(usize) -> bool,
) -> bool {
    if lazy && then(at) {
        return true;
    }
    let more = what.ends(text, at, ignore_case, &mut |end| {
        if one {
            then(end)
        } else {
            repeat(what, text, end, ignore_case, false, lazy, then)
        }
    });
    more || (!lazy && then(at))
}

/// The hits as the meaning of a hit says, found the slow way.
fn slow(
    node: &Node,
    hay: &[(char, usize)],
    whole_words: bool,
    ignore_case: bool,
) -> Vec<(usize, usize)> {
    let text: Vec<char> = hay
        .iter()
        .map(|&(c, _)| if c == LINE_HYPHEN { '-' } else { c })
        .collect();
    let mut hits = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let mut hit = None;
        if !whole_words || at == 0 || !in_word(hay, at - 1) {
            node.ends(&text, at, ignore_case, &mut |end| {
                let allowed =
                    (!whole_words || !in_word(hay, end)) && text[at..end].iter().any(|&c| c != ' ');
                if allowed {
                    hit = Some(end);
                }
                allowed
            });
        }
        match hit {
            Some(end) => {
                hits.push((at, end));
                at = end;
            }
            None => at += 1,
        }
    }
    hits
}

#[test]
fn random_patterns_give_the_hits_of_a_slow_search() {
    let letters = [
        'a',
        'b',
        'c',
        'č',
        'ž',
        'A',
        'Č',
        ' ',
        ' ',
        '-',
        '_',
        '1',
        LINE_HYPHEN,
    ];
    let mut rng = Rng(0x55_2026_1223);
    let (mut hits, mut steps) = (0, 0);
    for _ in 0..3000 {
        let node = Node::random(&mut rng, 4);
        let mut pattern = String::new();
        node.print(&mut pattern);
        let ignore_case = rng.below(2) == 0;
        let scanner = Scanner::new(&pattern, ignore_case).expect(&pattern);
        for _ in 0..6 {
            let text: Vec<(char, usize)> = (0..rng.below(13))
                .map(|i| (rng.pick(&letters), i))
                .collect();
            for whole_words in [false, true] {
                let fast = scanner.ranges(&text, whole_words, no_hurry());
                assert_eq!(
                    fast.found,
                    slow(&node, &text, whole_words, ignore_case),
                    "{pattern:?} on {text:?}, whole words {whole_words}, ignore case {ignore_case}"
                );
                assert!(!fast.cut);
                hits += fast.found.len();
                steps += fast.steps;
            }
        }
    }
    // The cases are not empty ones, and the VM had work to do.
    assert!(hits > 10_000, "{hits}");
    assert!(steps > 100_000, "{steps}");
}

/// Without the rules the VM is an ordinary leftmost-first engine: it agrees with `regex`, also
/// about matches of nothing.
#[test]
fn the_vm_without_rules_agrees_with_the_regex_crate() {
    let letters = ['a', 'b', 'c', 'č', 'ž', 'A', ' ', '-', '_', '1'];
    let mut rng = Rng(202_655);
    let fixed = [
        "a|ab|abc",
        "abc|ab|a",
        "ab|cd|a|abcd|c",
        "cat|category|ca",
        r"\w+?",
        "x*|a",
        r"(?m)^a|b$",
        r"\p{L}{2,3}",
        r"(?i)Č+?ž",
    ];
    for round in 0..3000 {
        let mut pattern = String::new();
        match fixed.get(round) {
            Some(p) => pattern.push_str(p),
            None => Node::random(&mut rng, 4).print(&mut pattern),
        }
        let scanner = Scanner::new(&pattern, false).expect(&pattern);
        for _ in 0..6 {
            let text: String = (0..rng.below(13)).map(|_| rng.pick(&letters)).collect();
            let places = (0..=text.len())
                .map(|i| Place {
                    start: text.is_char_boundary(i),
                    end: text.is_char_boundary(i),
                    min_end: i,
                })
                .collect();
            let mut vm = Vm::new(&scanner.nfa, &text, places);
            for at in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
                let found = vm.search(at, no_hurry()).unwrap();
                let engine = scanner
                    .regex
                    .find_at(&text, at)
                    .map(|m| (m.start(), m.end()));
                assert_eq!(found, engine, "{pattern:?} on {text:?} from {at}");
            }
        }
    }
}

#[test]
fn patterns_are_accepted_as_the_regex_crate_accepts_them() {
    for pattern in ["(", "[a-", r"\p{Nope}", r"(?-u:\xFF)", r"\w{1000}{1000}"] {
        let ours = Scanner::new(pattern, true).unwrap_err().to_string();
        let theirs = regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .unwrap_err()
            .to_string();
        assert_eq!(ours, theirs, "{pattern}");
    }
    for pattern in [r"\w{50}", r"(?m)^a$", r"\b{start}a\b{end}", r"(?-u:\b)a"] {
        assert!(Scanner::new(pattern, true).is_ok(), "{pattern}");
    }
}

/// A page of about `len` characters made of copies of `piece`.
fn page(piece: &str, len: usize) -> Vec<(char, usize)> {
    hay(&piece.repeat(len / piece.chars().count()))
}

/// The two patterns of #55 (and the pages that made them slow): the work of the VM grows with the
/// length of the page, not with its square. Steps are counted, not time.
#[test]
fn rejected_matches_cost_one_pass_over_the_page() {
    for (pattern, whole_words, piece) in
        [("[a-z].*m", true, "amb "), ("[a-z].*q|x*", false, "abc ")]
    {
        let scanner = Scanner::new(pattern, true).unwrap();
        let steps = |len| {
            let ranges = scanner.ranges(&page(piece, len), whole_words, no_hurry());
            assert!(!ranges.cut && ranges.found.is_empty(), "{pattern}");
            ranges.steps
        };
        let (half, whole) = (steps(100_000), steps(200_000));
        assert!(half > 100_000, "{pattern}: {half}");
        assert!(whole < half * 21 / 10, "{pattern}: {half} -> {whole}");
        assert!(whole < 200_000 * 30, "{pattern}: {whole}");
    }
}

#[test]
fn the_vm_stops_at_the_deadline() {
    let scanner = Scanner::new("[a-z].*m", true).unwrap();
    let text = page("amb ", 100_000);
    let ranges = scanner.ranges(&text, true, Instant::now());
    assert!(ranges.cut && ranges.found.is_empty() && ranges.steps == 0);
    // Inside a pass of the VM, not only between the matches.
    let flat: String = "amb ".repeat(25_000);
    let starts: Vec<usize> = (0..=flat.len()).collect();
    let places = places(&text, &starts, true);
    let mut vm = Vm::new(&scanner.nfa, &flat, places);
    assert!(vm.search(0, Instant::now()).is_err());
    assert!(vm.steps < 2 * CLOCK_EVERY, "{}", vm.steps);
}

/// The real times, by hand: `cargo test --release times_on_long_pages -- --ignored --nocapture`.
#[test]
#[ignore = "measures time"]
fn times_on_long_pages() {
    let prose = "The quick brown fox, číslo 2026-12-23, jumps over a lazy dog. ";
    for (pattern, whole_words, piece, len) in [
        ("[a-z].*m", true, "amb ", 200_000),
        ("[a-z].*q|x*", false, "abc ", 200_000),
        ("[a-z].*m", true, prose, 200_000),
        ("[a-z].*q|x*", false, prose, 200_000),
        ("[a-z].*m", true, prose, 3_000),
        ("[a-z].*q|x*", false, prose, 3_000),
        ("cat|dog", true, prose, 3_000),
        (r"\d{4}-\d{2}-\d{2}", false, prose, 3_000),
        (r"\p{L}{4,}", true, prose, 3_000),
        (r"\p{L}+n", true, prose, 3_000),
        (r"\p{L}+n", true, prose, 200_000),
        (r"\p{L}.*m", true, "amb ", 200_000),
        // Still quadratic: every hit is decided at the end of the page.
        ("[a-z].*Q|x", false, "x ", 3_000),
        ("[a-z].*Q|x", false, "x ", 20_000),
        ("[a-z].*Q|x", false, "x ", 200_000),
    ] {
        let scanner = Scanner::new(pattern, false).unwrap();
        let text = page(piece, len);
        for limit in [None, Some(Duration::from_millis(200))] {
            // Without a limit the quadratic case would run for minutes.
            if pattern == "[a-z].*Q|x" && len > 20_000 && limit.is_none() {
                continue;
            }
            let t = Instant::now();
            let deadline = limit.map_or_else(no_hurry, |l| t + l);
            let r = scanner.ranges(&text, whole_words, deadline);
            println!(
                "{pattern} | words {whole_words} | {len} chars of {:?} | {:?} | {} hits | cut {}",
                &piece[..piece.len().min(8)],
                t.elapsed(),
                r.found.len(),
                r.cut
            );
        }
    }
}
