//! The search of Quick Launch (#209): pure functions, no UI state.
//!
//! Every word typed has to be found in the tab, the name, the shortcut or the description of a
//! command; case and diacritics do not matter. The text is compared in a *folded* form that
//! remembers which bytes of the original every folded byte came from, so the highlight marks the
//! right letters of the original text.

use std::ops::Range;

/// Adds the form `c` is compared in: lower case without diacritics (possibly no or several
/// characters). The letters of Slovak, Czech, German, Polish, Hungarian, French and their
/// neighbours; a combining mark gives nothing.
pub fn fold_char(c: char, out: &mut String) {
    for lower in c.to_lowercase() {
        if is_mark(lower) {
            continue;
        }
        let plain = match lower {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => "a",
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => "c",
            'ď' | 'đ' => "d",
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
            'ğ' | 'ĝ' | 'ġ' | 'ģ' => "g",
            'í' | 'ì' | 'î' | 'ï' | 'ĩ' | 'ī' | 'į' | 'ı' => "i",
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ō' | 'ŏ' | 'ő' | 'ø' => "o",
            'ŕ' | 'ŗ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
            'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
            'ú' | 'ù' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
            'ý' | 'ÿ' | 'ŷ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            'ß' => "ss",
            'æ' => "ae",
            'œ' => "oe",
            _ => {
                out.push(lower);
                continue;
            }
        };
        out.push_str(plain);
    }
}

/// A combining diacritical mark (a text written with decomposed letters).
fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
}

/// The folded form of a text.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    text.chars().for_each(|c| fold_char(c, &mut out));
    out
}

/// A text and its folded form.
#[derive(Debug, Clone)]
pub struct Folded {
    pub original: String,
    folded: String,
    /// The bytes of the original character every byte of `folded` came from.
    source: Vec<Range<usize>>,
}

impl Folded {
    pub fn new(text: impl Into<String>) -> Self {
        let original = text.into();
        let mut folded = String::with_capacity(original.len());
        let mut source = Vec::with_capacity(original.len());
        for (at, c) in original.char_indices() {
            fold_char(c, &mut folded);
            source.resize(folded.len(), at..at + c.len_utf8());
        }
        Self {
            original,
            folded,
            source,
        }
    }

    /// The range of the original that the folded range `at` came from; the combining marks that
    /// follow belong to the last letter.
    fn original_range(&self, at: Range<usize>) -> Range<usize> {
        let start = self.source[at.start].start;
        let mut end = self.source[at.end - 1].end;
        end += self.original[end..]
            .chars()
            .take_while(|c| is_mark(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        start..end
    }

    /// Whether a folded `word` begins at the start of a word of the text.
    fn starts_a_word(&self, word: &str) -> bool {
        self.folded.match_indices(word).any(|(at, _)| {
            self.folded[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric())
        })
    }

    /// The ranges of the original where any of the folded `words` is, sorted and joined.
    fn marks(&self, words: &[String]) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = words
            .iter()
            .flat_map(|w| {
                self.folded
                    .match_indices(w.as_str())
                    .map(|(at, _)| self.original_range(at..at + w.len()))
            })
            .collect();
        found.sort_by_key(|r| (r.start, r.end));
        let mut joined: Vec<Range<usize>> = Vec::with_capacity(found.len());
        for r in found {
            match joined.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => joined.push(r),
            }
        }
        joined
    }
}

/// What is searched of one command.
#[derive(Debug, Clone)]
pub struct Entry {
    pub tab: Folded,
    pub name: Folded,
    pub shortcut: Folded,
    pub description: Folded,
}

/// A command found: its place in the entries and the parts of its name and description to
/// highlight (byte ranges of the original texts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub name: Vec<Range<usize>>,
    pub description: Vec<Range<usize>>,
}

/// The words of a query in folded form.
pub fn words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(fold)
        .filter(|w| !w.is_empty())
        .collect()
}

/// How good the hits of an entry are (smaller is better): a name that starts with everything typed is
/// the best, else the places of all words count, so one short word ("o") does not decide alone.
fn rank(e: &Entry, words: &[String]) -> usize {
    if e.name.folded.starts_with(&words.join(" ")) {
        return 0;
    }
    let of = |w: &String| {
        if e.name.folded.starts_with(w.as_str()) {
            0
        } else if e.name.starts_a_word(w) {
            1
        } else if e.name.folded.contains(w.as_str()) {
            2
        } else {
            3
        }
    };
    1 + words.iter().map(of).sum::<usize>()
}

/// The entries that have every word of `query`, the best first; within one rank in the order of
/// `entries` (the order of the ribbon). An empty query finds nothing.
pub fn search(query: &str, entries: &[Entry]) -> Vec<Hit> {
    let words = words(query);
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, Hit)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            words.iter().all(|w| {
                [&e.tab, &e.name, &e.shortcut, &e.description]
                    .iter()
                    .any(|f| f.folded.contains(w.as_str()))
            })
        })
        .map(|(index, e)| {
            let hit = Hit {
                index,
                name: e.name.marks(&words),
                description: e.description.marks(&words),
            };
            (rank(e, &words), hit)
        })
        .collect();
    // Stable: the order of the entries stays within a rank.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, hit)| hit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tab: &str, name: &str, shortcut: &str, description: &str) -> Entry {
        Entry {
            tab: Folded::new(tab),
            name: Folded::new(name),
            shortcut: Folded::new(shortcut),
            description: Folded::new(description),
        }
    }

    fn marked<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        ranges.iter().map(|r| &text[r.clone()]).collect()
    }

    #[test]
    fn diacritics_and_case_do_not_matter() {
        for (typed, text) in [
            ("tlacit", "Tlačiť"),
            ("TLAČIŤ", "tlacit"),
            ("zarovnat hore", "Zarovnať hore"),
            ("lodz", "Łódź"),
            ("grosse", "Größe"),
            ("tuko", "Tükő"),
            ("oeuvre", "Œuvre"),
            ("francais", "Français"),
        ] {
            let found = search(typed, &[entry("", text, "", "")]);
            assert_eq!(found.len(), 1, "{typed} in {text}");
        }
        assert!(search("tlacidlo", &[entry("", "Tlačiť", "", "")]).is_empty());
    }

    #[test]
    fn the_highlight_marks_letters_of_the_original() {
        let text = "Tlačiť súbor";
        let e = entry("", text, "", "");
        let hit = &search("acit sub", std::slice::from_ref(&e))[0];
        assert_eq!(marked(text, &hit.name), ["ačiť", "súb"]);
        // Overlapping and touching hits are one mark.
        let hit = &search("tla lac", &[e])[0];
        assert_eq!(marked(text, &hit.name), ["Tlač"]);
    }

    /// Letters whose lower case has another length, letters that fold to two, and combining
    /// marks: every range is on character boundaries (slicing would panic otherwise).
    #[test]
    fn ranges_stay_on_char_boundaries() {
        // U+023A is 2 bytes, its lower case 3; U+0130 lower case is "i" and a combining dot.
        let text = "Ⱥ İx straße";
        let e = entry("", text, "", "");
        for (query, want) in [("x", "x"), ("i", "İ"), ("ss", "ß"), ("s", "s"), ("ⱥ", "Ⱥ")] {
            let hit = &search(query, std::slice::from_ref(&e))[0];
            assert_eq!(marked(text, &hit.name)[0], want, "{query}");
        }
        // Half of the "ss" of ß marks the whole letter.
        let hit = &search("ase", std::slice::from_ref(&e));
        assert!(hit.is_empty());
        let hit = &search("ase", &[entry("", "aß e", "", "")]);
        assert!(hit.is_empty());
        let hit = &search("as", &[entry("", "aße", "", "")])[0];
        assert_eq!(marked("aße", &hit.name), ["aß"]);
        // "Č" written as C and a combining caron: the mark goes with its letter.
        let text = "C\u{30c}i\u{301}slo";
        let e = entry("", text, "", "");
        let hit = &search("ci", std::slice::from_ref(&e))[0];
        assert_eq!(marked(text, &hit.name), ["C\u{30c}i\u{301}"]);
        let hit = &search("c", &[e])[0];
        assert_eq!(marked(text, &hit.name), ["C\u{30c}"]);
        // A combining mark alone is no word.
        assert!(search("\u{301}", &[entry("", "a", "", "")]).is_empty());
    }

    #[test]
    fn every_word_must_be_somewhere() {
        let e = [entry("View", "Zoom In", "Ctrl++", "Show the page larger")];
        for q in ["view zoom", "larger ctrl", "zoom page"] {
            assert_eq!(search(q, &e).len(), 1, "{q}");
        }
        assert!(search("zoom out", &e).is_empty());
        assert!(search("  ", &e).is_empty());
        // A word does not run from one field into the next.
        assert!(search("viewzoom", &e).is_empty());
        let hit = &search("page", &e)[0];
        assert_eq!(marked("Show the page larger", &hit.description), ["page"]);
        assert!(hit.name.is_empty());
    }

    #[test]
    fn a_hit_in_the_name_comes_first() {
        let e = [
            entry("Open", "Zoom", "", ""),
            entry("", "Reopen", "", ""),
            entry("", "Show Open Log", "", ""),
            entry("", "Other", "", "Open it"),
            entry("", "Open", "", ""),
            entry("", "Open With", "", ""),
        ];
        let order: Vec<usize> = search("open", &e).iter().map(|h| h.index).collect();
        assert_eq!(order, [4, 5, 2, 1, 0, 3]);
    }

    /// "o" also starts "Otvoriť": the name typed in full wins all the same.
    #[test]
    fn all_words_decide_the_order() {
        let e = [
            entry("", "Otvoriť v predvolenom programe", "", ""),
            entry("", "O programe", "", "Verzia programu"),
            entry("", "Zoom", "", "O programe"),
        ];
        let order = |q: &str| -> Vec<usize> { search(q, &e).iter().map(|h| h.index).collect() };
        assert_eq!(order("o programe"), [1, 0, 2]);
        assert_eq!(order("programe o"), [0, 1, 2]);
    }
}
