use super::*;

fn styled(text: &str, bold: bool) -> Run {
    Run {
        text: text.into(),
        style: Style {
            bold,
            ..Style::default()
        },
        link: None,
    }
}

#[test]
fn spaces_are_collapsed_and_trimmed_like_the_text() {
    let runs = vec![
        Run::plain("  "),
        styled("a", true),
        Run::plain(" "),
        Run::plain(" "),
        styled("b", true),
        Run::plain(" "),
    ];
    let runs = collapse_spaces(runs);
    assert_eq!(plain_text(&runs), "a b");
}

#[test]
fn a_space_between_two_bold_words_is_bold() {
    let runs = vec![styled("one", true), Run::plain(" "), styled("two", true)];
    let merged = normalize(&runs, true, None);
    assert_eq!(merged, vec![styled("one two", true)]);
    // Between a bold and a plain word the space stays plain.
    let runs = vec![styled("one", true), Run::plain(" "), Run::plain("two")];
    let merged = normalize(&runs, true, None);
    assert_eq!(merged, vec![styled("one", true), Run::plain(" two")]);
}

#[test]
fn a_heading_loses_its_bold_and_the_usual_family() {
    let arial: Arc<str> = "Arial".into();
    let runs = vec![Run {
        text: "Title".into(),
        style: Style {
            bold: true,
            family: Some(arial),
            ..Style::default()
        },
        link: None,
    }];
    assert_eq!(
        normalize(&runs, false, Some("Arial")),
        vec![Run::plain("Title")]
    );
    assert!(
        normalize(&runs, true, Some("Times"))
            .first()
            .is_some_and(|r| r.style.bold)
    );
}

#[test]
fn the_text_after_a_marker_keeps_its_runs() {
    let runs = vec![Run::plain("1. "), styled("bold", true), Run::plain(" tail")];
    let rest = drop_prefix(&runs, 2);
    assert_eq!(rest, vec![styled("bold", true), Run::plain(" tail")]);
}

#[test]
fn a_separator_looks_like_the_text_before_it() {
    let mut text = String::from("bold");
    let mut runs = vec![styled("bold", true)];
    push_sep(&mut text, &mut runs, "-");
    assert_eq!(text, "bold-");
    assert_eq!(runs, vec![styled("bold-", true)]);
}
