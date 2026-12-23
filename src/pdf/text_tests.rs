use super::*;

#[test]
fn pages_are_joined_by_a_line_break() {
    assert_eq!(
        join_pages(["one", "", "two\r\n", "three"]),
        "one\r\ntwo\r\nthree"
    );
    assert_eq!(join_pages(["", ""]), "");
}

#[test]
fn finds_case_insensitive_by_default() {
    let t = sample("Hello hello HELLO");
    let hits = find(&t, "hello", SearchOptions::default());
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[1], Hit { start: 6, len: 5 });
    let options = SearchOptions {
        match_case: true,
        ..SearchOptions::default()
    };
    let exact = find(&t, "hello", options);
    assert_eq!(exact, vec![Hit { start: 6, len: 5 }]);
}

#[test]
fn whitespace_and_line_breaks_are_one_space() {
    let t = sample("foo \r\n  bar");
    assert_eq!(
        find(&t, "foo bar", SearchOptions::default()),
        vec![Hit { start: 0, len: 11 }]
    );
    assert!(find(&t, "  ", SearchOptions::default()).is_empty());
    assert!(find(&t, "", SearchOptions::default()).is_empty());
}

#[test]
fn whole_words_do_not_match_inside_a_word() {
    let whole = SearchOptions {
        whole_words: true,
        ..SearchOptions::default()
    };
    let starts = |text: &str, query: &str, options| -> Vec<usize> {
        find(&sample(text), query, options)
            .iter()
            .map(|h| h.start)
            .collect()
    };
    assert!(starts("concatenate", "cat", whole).is_empty());
    assert_eq!(starts("concatenate", "cat", SearchOptions::default()), [3]);
    // Punctuation, spaces, line breaks and the ends of the page are word boundaries.
    assert_eq!(
        starts("cat (cat)\r\ncat. cat", "cat", whole),
        [0, 5, 11, 16]
    );
    // A rejected match does not hide the next one; digits belong to the word.
    assert_eq!(starts("cats cat cat2 2cat", "cat", whole), [5]);
    assert_eq!(starts("aaa aa", "aa", whole), [4]);
    // Letters with diacritics are letters.
    assert_eq!(starts("čajník čaj", "čaj", whole), [7]);
    assert!(starts("račaj", "čaj", whole).is_empty());
    // A phrase is checked at its two ends only, and the case option still applies.
    assert_eq!(starts("big cat sat", "cat sat", whole), [4]);
    assert!(starts("bobcat sat", "cat sat", whole).is_empty());
    let both = SearchOptions {
        match_case: true,
        ..whole
    };
    assert_eq!(starts("Cat cat Cats", "Cat", both), [0]);
}

#[test]
fn words_divided_at_a_line_end_are_joined() {
    // As PDFium reports `concate-` / `nate`: the marker, no line break.
    let mut t = sample("We concate\u{2}nate it");
    for c in &mut t.chars[11..] {
        c.rect.y0 += 20.0;
        c.rect.y1 += 20.0;
    }
    let whole = SearchOptions {
        whole_words: true,
        ..SearchOptions::default()
    };
    for options in [SearchOptions::default(), whole] {
        let hits = find(&t, "concatenate", options);
        assert_eq!(hits, [Hit { start: 3, len: 12 }]);
        // Highlighted on both lines.
        assert_eq!(t.line_rects(3, 14).len(), 2);
        assert_eq!(find(&t, "concate-nate", options), hits);
    }
    // Neither half is a word of its own; without the option they are found as parts.
    assert!(find(&t, "concate", whole).is_empty());
    assert!(find(&t, "nate", whole).is_empty());
    assert_eq!(
        find(&t, "concate", SearchOptions::default()),
        [Hit { start: 3, len: 7 }]
    );
    assert_eq!(
        find(&t, "concate-", SearchOptions::default()),
        [Hit { start: 3, len: 8 }]
    );
    assert_eq!(
        find(&t, "-nate", SearchOptions::default()),
        [Hit { start: 10, len: 5 }]
    );
    // The halves are not two words any more.
    assert!(find(&t, "concate nate", SearchOptions::default()).is_empty());
    // A real hyphen at a line end stays findable; a line break after the marker is not a
    // space.
    let t = sample("a well\u{2}\r\nknown fact");
    assert_eq!(find(&t, "well-known fact", whole).len(), 1);
    assert_eq!(find(&t, "wellknown", whole).len(), 1);
    let t = sample("a well\u{2}known fact");
    let hit = find(&t, "known", SearchOptions::default())[0];
    assert_eq!(snippet(&t, hit, 100).before, "a well-");
    // After a digit or a space PDFium keeps `-` and the line break: not joined.
    let t = sample("10-\r\n20");
    assert!(find(&t, "10-20", SearchOptions::default()).is_empty());
    assert_eq!(find(&t, "10- 20", SearchOptions::default()).len(), 1);
}

fn regex() -> SearchOptions {
    SearchOptions {
        regex: true,
        ..SearchOptions::default()
    }
}

/// The texts of the hits, as they are on the page.
fn matched(text: &str, query: &str, options: SearchOptions) -> Vec<String> {
    let page = sample(text);
    find(&page, query, options)
        .iter()
        .map(|h| {
            page.chars[h.start..h.start + h.len]
                .iter()
                .map(|c| c.ch)
                .collect()
        })
        .collect()
}

#[test]
fn regular_expressions_map_back_to_the_page() {
    // Letters of more than one byte before and inside a match.
    assert_eq!(
        find(
            &sample("žltý kôň 2026-12-07"),
            r"\d{4}-\d{2}-\d{2}",
            regex()
        ),
        [Hit { start: 9, len: 10 }]
    );
    assert_eq!(
        matched("čaj čučoriedka", "č[a-z]č\\p{L}+", regex()),
        ["čučoriedka"]
    );
    assert_eq!(
        matched("color colour", "colou?r", regex()),
        ["color", "colour"]
    );
    // A line break is one space of the searched text; the pattern is not normalized.
    assert_eq!(
        matched("foo \r\n bar", r"foo\s+bar", regex()),
        ["foo \r\n bar"]
    );
    assert_eq!(matched("foo \r\n bar", "o b", regex()), ["o \r\n b"]);
    assert!(matched("foo bar", "foo  bar", regex()).is_empty());
    assert_eq!(matched("a1 b2", "[a-z] ", regex()), Vec::<String>::new());
}

#[test]
fn matches_of_nothing_are_not_hits() {
    for pattern in ["^", "$", "x*", r"\b", "|z", r"\s+"] {
        assert!(matched("abc def", pattern, regex()).is_empty(), "{pattern}");
    }
    assert_eq!(matched("baaab a", "a*", regex()), ["aaa", "a"]);
    // Nothing is not a hit, so the next alternative at the same place counts (#55).
    assert_eq!(matched("abc def", "|a", regex()), ["a"]);
}

#[test]
fn invalid_patterns_are_errors() {
    assert!(Matcher::new("(", regex()).is_err());
    assert!(Matcher::new("[a-", regex()).is_err());
    // The same text is an ordinary query without the option.
    assert_eq!(matched("f(x)", "(", SearchOptions::default()), ["("]);
}

#[test]
fn regular_expressions_follow_match_case_and_whole_words() {
    let case = SearchOptions {
        match_case: true,
        ..regex()
    };
    assert_eq!(matched("Čaj čaj", "čaj", regex()), ["Čaj", "čaj"]);
    assert_eq!(matched("Čaj čaj", "čaj", case), ["čaj"]);
    let whole = SearchOptions {
        whole_words: true,
        ..regex()
    };
    assert_eq!(matched("cats cat 2cat cat_", "cat", whole), ["cat", "cat"]);
    assert_eq!(matched("12345 12", r"\d{2}", whole), ["12"]);
    assert_eq!(matched("račaj čaje čaj", "ča.", whole), ["čaj"]);
    let both = SearchOptions {
        match_case: true,
        ..whole
    };
    assert_eq!(matched("Cat cat Cats", "C\\w+", both), ["Cat", "Cats"]);
}

#[test]
fn regular_expressions_join_words_divided_at_a_line_end() {
    let page = "We concate\u{2}nate a well\u{2}known fact";
    for pattern in ["concatenate", r"concat\w+", "concate-nate"] {
        assert_eq!(
            matched(page, pattern, regex()),
            ["concate\u{2}nate"],
            "{pattern}"
        );
    }
    assert_eq!(
        matched(page, "well-known|fact", regex()),
        ["well\u{2}known", "fact"]
    );
    assert_eq!(matched(page, "wellkn", regex()), ["well\u{2}kn"]);
    let whole = SearchOptions {
        whole_words: true,
        ..regex()
    };
    assert_eq!(
        matched(page, r"\p{L}{4,}", whole),
        ["concate\u{2}nate", "well\u{2}known", "fact"]
    );
    assert!(matched(page, "concate|nate|well|known", whole).is_empty());
    // Two markers: the second one is not an end of a word.
    assert!(matched("a\u{2}b\u{2}c", "a-b", whole).is_empty());
}

#[test]
fn a_regular_expression_stops_at_its_time_limit() {
    let t = sample("cat cat cat");
    let mut m = Matcher::new("cat", regex()).unwrap();
    assert_eq!(m.find(&t).0.len(), 3);
    assert!(!m.find(&t).1);
    // No time at all: the first match is kept and the page is reported as cut.
    m.page_time = Duration::ZERO;
    assert_eq!(m.find(&t), (vec![Hit { start: 0, len: 3 }], true));
    // The same for a page that is searched twice, and not for a plain query.
    assert!(m.find(&sample("a cat con\u{2}cat")).1);
    let plain = Matcher::new("cat", SearchOptions::default()).unwrap();
    assert!(!plain.find(&t).1);
}

#[test]
fn whole_words_restart_at_the_next_word() {
    let whole = SearchOptions {
        whole_words: true,
        ..regex()
    };
    // Rejected inside a word, then found after the following boundary.
    assert_eq!(matched("scat, cat", "cat", whole), ["cat"]);
    assert_eq!(matched("ab_cd", "[a-z]+", whole), ["ab", "cd"]);
    assert_eq!(matched("xa čč a", "a|čč", whole), ["čč", "a"]);
    // A match may start with something that is not a letter, right after a rejected one.
    assert_eq!(matched("a1 -2", r"-?\d", whole), ["-2"]);
}

#[test]
fn a_search_builds_one_hit_over_the_limit_at_most() {
    let t = sample(&"a ".repeat(MAX_HITS - 1));
    let m = Matcher::new("a", SearchOptions::default()).unwrap();
    let claimed = AtomicUsize::new(0);
    assert_eq!(m.find_with_snippets(&t, &claimed).found.len(), MAX_HITS - 1);
    // The next page gets the room that is left, plus the one that tells there are more.
    assert_eq!(m.find_with_snippets(&t, &claimed).found.len(), 2);
    assert!(m.find_with_snippets(&t, &claimed).found.is_empty());
}

#[test]
fn hits_do_not_overlap() {
    let t = sample("aaaa");
    assert_eq!(find(&t, "aa", SearchOptions::default()).len(), 2);
}

#[test]
fn snippets_keep_the_context_and_mark_the_cuts() {
    let t = sample("alpha beta\r\ngamma delta epsilon");
    let hit = find(&t, "gamma", SearchOptions::default())[0];
    let s = snippet(&t, hit, 8);
    assert_eq!(s.hit, "gamma");
    assert_eq!(s.before, "…a beta ");
    assert_eq!(s.after, " delta e…");
    // Whole text in reach: no marks, edges trimmed.
    let s = snippet(&t, hit, 100);
    assert_eq!(s.before, "alpha beta ");
    assert_eq!(s.after, " delta epsilon");
    // A hit across a line break is one line; a long hit is cut.
    let t = sample(&format!("x {}", "word ".repeat(40)));
    let hit = Hit { start: 2, len: 150 };
    assert!(snippet(&t, hit, 5).hit.ends_with('…'));
}

#[test]
fn text_between_is_clamped_and_order_free() {
    let t = sample("abcdef");
    assert_eq!(t.text_between(1, 3), "bcd");
    assert_eq!(t.text_between(3, 1), "bcd");
    assert_eq!(t.text_between(4, 99), "ef");
    assert_eq!(PageText::default().text_between(0, 3), "");
}

#[test]
fn a_copied_line_end_hyphen_is_a_hyphen_and_a_line_break() {
    let t = sample("concate\u{2}nate");
    assert_eq!(t.text_between(0, 11), "concate-\r\nnate");
    // Up to the hyphen: no line break at the end. From it: the break stays.
    assert_eq!(t.text_between(0, 7), "concate-");
    assert_eq!(t.text_between(7, 11), "-\r\nnate");
    // A break that is there already is not doubled.
    let t = sample("well\u{2}\r\nknown");
    assert_eq!(t.text_between(0, 11), "well-\r\nknown");
}

#[test]
fn char_at_picks_the_nearest_box() {
    let mut t = sample("abc");
    t.chars[1].rect = TextRect::default(); // no box: never picked
    assert_eq!(t.char_at(5.0, 5.0, 3.0), Some(0));
    assert_eq!(t.char_at(25.0, 5.0, 3.0), Some(2));
    assert_eq!(t.char_at(200.0, 5.0, 3.0), None);
}

#[test]
fn line_rects_merge_a_line_and_split_lines() {
    let mut t = sample("abcd");
    t.chars[2].rect.y0 += 20.0; // the last two chars are on the next line
    t.chars[2].rect.y1 += 20.0;
    t.chars[3].rect.y0 += 20.0;
    t.chars[3].rect.y1 += 20.0;
    let r = t.line_rects(0, 3);
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].x0, r[0].x1), (0.0, 20.0));
    assert_eq!((r[1].x0, r[1].x1), (20.0, 40.0));
}

/// #66: text that runs down the screen is one line, not a box per character; a column next
/// to it is another line.
#[test]
fn lines_follow_text_that_runs_down() {
    let mut t = sample("abcde");
    for (i, c) in t.chars.iter_mut().enumerate() {
        let (x, y) = if i < 3 { (0.0, i) } else { (30.0, i - 3) };
        c.rect = TextRect {
            x0: x,
            y0: y as f32 * 8.0,
            x1: x + 12.0,
            y1: y as f32 * 8.0 + 8.0,
        };
        c.dir = TextDir::Down;
    }
    let lines = t.lines(0, 4);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].dir, TextDir::Down);
    assert_eq!(
        lines[0].rect,
        TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: 12.0,
            y1: 24.0
        }
    );
    assert_eq!(
        lines[1].rect,
        TextRect {
            x0: 30.0,
            y0: 0.0,
            x1: 42.0,
            y1: 16.0
        }
    );
    // Sideways text stacked like this stays a box per line.
    for c in &mut t.chars {
        c.dir = TextDir::Right;
    }
    assert_eq!(t.lines(0, 2).len(), 3);
}

#[test]
fn the_direction_counts_the_turn_of_the_page() {
    use TextDir::*;
    assert_eq!(TextDir::from_angle(0.0, 0), Right);
    assert_eq!(TextDir::from_angle(0.0, 90), Down);
    assert_eq!(TextDir::from_angle(0.0, 180), Left);
    assert_eq!(TextDir::from_angle(0.0, 270), Up);
    assert_eq!(TextDir::from_angle(270.0, 0), Up);
    assert_eq!(TextDir::from_angle(90.0, 0), Down);
    assert_eq!(TextDir::from_angle(270.0, 90), Right);
    assert_eq!(TextDir::from_angle(355.0, 90), Down);
    assert_eq!(TextDir::from_angle(45.0, 0), Right);
}

/// #55: *Whole words* tries the other lengths and alternatives at the same start.
#[test]
fn whole_words_try_every_length_at_a_start() {
    let whole = SearchOptions {
        whole_words: true,
        ..regex()
    };
    assert_eq!(matched("a category", "cat|category", whole), ["category"]);
    assert_eq!(matched("a category", "category|cat", whole), ["category"]);
    assert_eq!(matched("abc ab a", "a|ab|abc", whole), ["abc", "ab", "a"]);
    assert_eq!(matched("one two", r"\w+?", whole), ["one", "two"]);
    assert_eq!(
        matched("čajník čaj", "čaj|čajník", whole),
        ["čajník", "čaj"]
    );
    // A preferred match of nothing or of spaces does not hide a real one.
    assert_eq!(matched("a foo", "x*|foo", regex()), ["foo"]);
    assert_eq!(matched("a  b", " *?|b", regex()), ["b"]);
    assert!(matched("a b c", " +| *", whole).is_empty());
    assert_eq!(matched("a _ _b", "_|_b", whole), ["_", "_b"]);
    assert_eq!(matched("12a 12 123", "12|123", whole), ["12", "123"]);
    // Look-arounds of the pattern see the whole page.
    assert_eq!(matched("cats cat", "^cat|cat$", whole), ["cat"]);
    assert_eq!(matched("cats cat", r"\bcat\b|^c\w", whole), ["cat"]);
    assert_eq!(matched("cat_ cat", r"cat\b|cat_", whole), ["cat_", "cat"]);
    // Next to a hyphen at a line end a word goes on.
    assert!(matched("con\u{2}cat", "con|cat|con-", whole).is_empty());
    assert_eq!(
        matched("con\u{2}cat", "con|con-cat", whole),
        ["con\u{2}cat"]
    );
}
