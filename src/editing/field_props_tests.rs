//! Tests of the properties of a field turned into changes (#122): every refusal and its reason, what
//! is kept valid when the choices or the limit change, and that a window opened and applied without
//! a change makes none.

use super::*;
use crate::pdf::text::TextRect;

fn field(name: &str, kind: FieldKind) -> Field {
    Field {
        page: 0,
        rect: TextRect {
            x0: 10.0,
            y0: 10.0,
            x1: 110.0,
            y1: 30.0,
        },
        name: name.into(),
        group: 7,
        kind,
        value: String::new(),
        selected: Vec::new(),
        checked: false,
        font: String::new(),
        default: Vec::new(),
        required: false,
        export: None,
        design: Arc::new(FieldDesign::default()),
        tab: None,
    }
}

fn text(name: &str) -> Field {
    field(
        name,
        FieldKind::Text {
            multiline: false,
            password: false,
            comb: false,
            max_len: None,
        },
    )
}

fn choice(export: &str, label: &str) -> Choice {
    Choice {
        export: export.into(),
        label: label.into(),
    }
}

fn combo(name: &str) -> Field {
    field(
        name,
        FieldKind::Combo {
            choices: vec![
                choice("r", "Red"),
                choice("g", "Green"),
                choice("b", "Blue"),
            ],
            editable: false,
        },
    )
}

fn with_group(mut f: Field, group: u64) -> Field {
    f.group = group;
    f
}

/// Applies `edit` to the properties of the widget with key 1 among `all`.
fn apply(
    all: &[(AnnotKey, Field)],
    edit: impl FnOnce(&mut Props),
) -> Result<Vec<Change>, PropsError> {
    let target = all[0].clone();
    let before = Props::of(&target.1);
    let mut now = before.clone();
    edit(&mut now);
    props_changes(&before, &now, &[target], all, "Ubuntu")
}

fn after(changes: &[Change], index: usize) -> Field {
    match &changes[index].after {
        Some(Annot::Field(f)) => f.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_window_applied_without_a_change_makes_none() {
    let mut radio = field(
        "Colour",
        FieldKind::Radio {
            on: "a".into(),
            clear: false,
        },
    );
    let mut list = field(
        "L",
        FieldKind::List {
            choices: vec![choice("a", "A"), choice("b", "B")],
            multi: true,
        },
    );
    list.selected = vec![1];
    radio.design = Arc::new(FieldDesign {
        font: FormFont::Other("ZaDb".into()),
        ..FieldDesign::default()
    });
    let mut button = field("Go", FieldKind::Button);
    button.design = Arc::new(FieldDesign {
        action: ButtonAction::Kept,
        ..FieldDesign::default()
    });
    let mut deep = text("form.address.street");
    deep.default = vec!["x".into()];
    deep.value = "y".into();
    for f in [text("A"), combo("C"), radio, list, button, deep] {
        let all = vec![(1, f.clone())];
        assert_eq!(apply(&all, |_| {}), Ok(Vec::new()), "{}", f.name);
    }
}

#[test]
fn names_are_checked_with_the_reason() {
    let all = vec![
        (1, text("One")),
        (2, with_group(text("Two"), 8)),
        (3, with_group(text("Box.inner"), 9)),
    ];
    let name = |text: &str| {
        let text = text.to_owned();
        apply(&all, move |p| p.name = text)
    };
    assert_eq!(name(""), Err(PropsError::EmptyName));
    assert_eq!(name("   "), Err(PropsError::EmptyName));
    assert_eq!(name("a.b"), Err(PropsError::DotInName));
    assert_eq!(name("a\nb"), Err(PropsError::BadName));
    assert_eq!(name("Two"), Err(PropsError::NameTaken("Two".into())));
    // A name that is the start of a longer one is taken as well.
    assert_eq!(name("Box"), Err(PropsError::NameTaken("Box".into())));
    let ok = name(" Three ").unwrap();
    assert_eq!(after(&ok, 0).name, "Three");
    // Only the last part of a name of a file changes.
    let all = vec![(1, text("form.address.street"))];
    let ok = apply(&all, |p| p.name = "road".into()).unwrap();
    assert_eq!(after(&ok, 0).name, "form.address.road");
}

#[test]
fn the_widgets_of_a_field_change_together_and_a_radio_group_keeps_its_states() {
    let radio = |on: &str| {
        field(
            "Group",
            FieldKind::Radio {
                on: on.into(),
                clear: false,
            },
        )
    };
    let all = vec![
        (1, radio("a")),
        (2, radio("b")),
        (3, with_group(text("Other"), 9)),
    ];
    let renamed = apply(&all, |p| p.name = "Q".into()).unwrap();
    assert_eq!(renamed.len(), 2);
    assert!(renamed.iter().all(|c| c.key != Some(3)));
    assert_eq!(after(&renamed, 1).name, "Q");
    // The export value is the one widget's alone; it must be free in the group.
    let on = |text: &str| {
        let text = text.to_owned();
        apply(&all, move |p| {
            if let KindProps::Radio { on, .. } = &mut p.kind {
                *on = text;
            }
        })
    };
    assert_eq!(on("b"), Err(PropsError::OnStateTaken("b".into())));
    assert_eq!(on(""), Err(PropsError::EmptyOnState));
    assert_eq!(on("Off"), Err(PropsError::EmptyOnState));
    let ok = on("c").unwrap();
    assert_eq!(ok.len(), 1);
    assert!(matches!(&after(&ok, 0).kind, FieldKind::Radio { on, .. } if on == "c"));
    // Switching the group off is for every button.
    let ok = apply(&all, |p| {
        if let KindProps::Radio { clear, .. } = &mut p.kind {
            *clear = true;
        }
    })
    .unwrap();
    assert_eq!(ok.len(), 2);
}

#[test]
fn text_options_the_limit_and_the_default() {
    let mut f = text("A");
    f.value = "hello".into();
    let all = vec![(1, f)];
    let set = |max: &str, comb: bool, default: &str| {
        let (max, default) = (max.to_owned(), default.to_owned());
        apply(&all, move |p| {
            if let KindProps::Text {
                max_len,
                comb: c,
                default: d,
                ..
            } = &mut p.kind
            {
                *max_len = max;
                *c = comb;
                *d = default;
            }
        })
    };
    assert_eq!(set("abc", false, ""), Err(PropsError::BadLimit));
    assert_eq!(set("0", false, ""), Err(PropsError::BadLimit));
    assert_eq!(set("-3", false, ""), Err(PropsError::BadLimit));
    assert_eq!(set("", true, ""), Err(PropsError::CombNeedsLimit));
    // The value in the field is longer than the new limit: refused, not cut.
    assert_eq!(set("3", false, ""), Err(PropsError::TooLong(3)));
    assert_eq!(set("5", false, "toolong"), Err(PropsError::TooLong(5)));
    let ok = set("10", true, "").unwrap();
    assert!(matches!(
        after(&ok, 0).kind,
        FieldKind::Text {
            comb: true,
            max_len: Some(10),
            ..
        }
    ));
    // A new default fills an empty field, and not one that has a value.
    let empty = vec![(1, text("A"))];
    let ok = apply(&empty, |p| {
        if let KindProps::Text { default, .. } = &mut p.kind {
            *default = "dflt".into();
        }
    })
    .unwrap();
    let f = after(&ok, 0);
    assert_eq!(
        (f.value.as_str(), f.default.as_slice()),
        ("dflt", &["dflt".to_owned()][..])
    );
    let ok = set("", false, "dflt").unwrap();
    assert_eq!(after(&ok, 0).value, "hello");
}

#[test]
fn choices_are_checked_and_the_values_follow_them() {
    let mut f = combo("C");
    f.value = "g".into();
    f.default = vec!["g".into()];
    let all = vec![(1, f)];
    let rows = |edit: fn(&mut Vec<ChoiceRow>)| {
        apply(&all, move |p| {
            if let KindProps::Combo { choices, .. } = &mut p.kind {
                edit(choices);
            }
        })
    };
    assert_eq!(
        rows(|c| c[1].label = " ".into()),
        Err(PropsError::ChoiceNoLabel)
    );
    assert_eq!(
        rows(|c| c[1].export = "r".into()),
        Err(PropsError::ChoiceTwice("r".into()))
    );
    // A row without an export value uses its label.
    let ok = rows(|c| {
        c.push(ChoiceRow {
            label: "Pink".into(),
            ..ChoiceRow::default()
        })
    })
    .unwrap();
    let FieldKind::Combo { choices, .. } = after(&ok, 0).kind else {
        panic!()
    };
    assert_eq!(choices[3], choice("Pink", "Pink"));
    // The chosen row goes: the value and the default are gone with it, the others stay valid.
    let ok = rows(|c| {
        c.remove(1);
    })
    .unwrap();
    let f = after(&ok, 0);
    assert_eq!(f.value, "");
    assert!(f.default.is_empty());
    // An editable box takes any text.
    let ok = apply(&all, |p| {
        if let KindProps::Combo {
            choices, editable, ..
        } = &mut p.kind
        {
            choices.remove(1);
            *editable = true;
        }
    })
    .unwrap();
    assert_eq!(after(&ok, 0).value, "g");
    // A default that is no choice.
    assert_eq!(
        apply(&all, |p| {
            if let KindProps::Combo { default, .. } = &mut p.kind {
                *default = "zzz".into();
            }
        }),
        Err(PropsError::BadDefault)
    );
}

#[test]
fn a_list_that_allows_several_keeps_its_selection_by_export_value() {
    let mut f = field(
        "L",
        FieldKind::List {
            choices: vec![choice("a", "A"), choice("b", "B"), choice("c", "C")],
            multi: true,
        },
    );
    f.selected = vec![1, 2];
    let all = vec![(1, f)];
    // The first row goes: the indexes move.
    let ok = apply(&all, |p| {
        if let KindProps::List { choices, .. } = &mut p.kind {
            choices.remove(0);
        }
    })
    .unwrap();
    assert_eq!(after(&ok, 0).selected, vec![0, 1]);
    // Moved up: b and c swap places with a.
    let ok = apply(&all, |p| {
        if let KindProps::List { choices, .. } = &mut p.kind {
            choices.swap(0, 2);
        }
    })
    .unwrap();
    assert_eq!(after(&ok, 0).selected, vec![0, 1]);
    // Only one choice from now on: the first one that was selected stays the value.
    let ok = apply(&all, |p| {
        if let KindProps::List { multi, .. } = &mut p.kind {
            *multi = false;
        }
    })
    .unwrap();
    let f = after(&ok, 0);
    assert!(f.selected.is_empty());
    assert_eq!(f.value, "b");
}

#[test]
fn a_button_takes_an_address_that_is_ascii_and_allowed() {
    let all = vec![(1, field("Go", FieldKind::Button))];
    let go = |uri: &str| {
        let uri = uri.to_owned();
        apply(&all, move |p| {
            if let KindProps::Button { action, .. } = &mut p.kind {
                *action = ActionProps::Web(uri);
            }
        })
    };
    for bad in [
        "",
        "  ",
        "javascript:alert(1)",
        "file:///c:/x",
        "http://príklad.sk/",
    ] {
        assert_eq!(go(bad), Err(PropsError::BadAddress), "{bad}");
    }
    let ok = go("www.example.com").unwrap();
    assert_eq!(
        after(&ok, 0).design.action,
        ButtonAction::Uri("http://www.example.com".into())
    );
    let ok = apply(&all, |p| {
        if let KindProps::Button { caption, action } = &mut p.kind {
            *caption = "Send".into();
            *action = ActionProps::Reset;
        }
    })
    .unwrap();
    let f = after(&ok, 0);
    assert_eq!(f.design.caption, "Send");
    assert_eq!(f.design.action, ButtonAction::Reset);
    // The action of a file stays as it is.
    let mut kept = field("Go", FieldKind::Button);
    kept.design = Arc::new(FieldDesign {
        action: ButtonAction::Kept,
        ..FieldDesign::default()
    });
    let ok = apply(&[(1, kept)], |p| {
        if let KindProps::Button { caption, .. } = &mut p.kind {
            *caption = "x".into();
        }
    })
    .unwrap();
    assert_eq!(after(&ok, 0).design.action, ButtonAction::Kept);
}

#[test]
fn look_numbers_and_the_font_of_a_redrawn_field() {
    let all = vec![(1, text("A"))];
    assert_eq!(
        apply(&all, |p| p.border_width = -1.0),
        Err(PropsError::BadNumber)
    );
    assert_eq!(
        apply(&all, |p| {
            p.auto_size = false;
            p.size = 5000.0;
        }),
        Err(PropsError::BadNumber)
    );
    let ok = apply(&all, |p| {
        p.font = FormFont::Courier;
        p.auto_size = false;
        p.size = 14.0;
        p.color = [255, 0, 0];
        p.background = None;
        p.border = Some([0, 0, 255]);
        p.border_width = 2.0;
        p.align = 2;
        p.tooltip = "tip".into();
        p.required = true;
    })
    .unwrap();
    let f = after(&ok, 0);
    assert_eq!(f.font, "Courier New");
    assert_eq!(f.design.size, 14.0);
    assert_eq!(f.design.border, Some([0, 0, 255]));
    assert!(f.required && f.design.tooltip == "tip");
    // Auto again.
    let all = vec![(1, f)];
    let ok = apply(&all, |p| p.auto_size = true).unwrap();
    assert_eq!(after(&ok, 0).design.size, 0.0);
    // The usual font for the other families.
    assert_eq!(form_font_name(&FormFont::Helvetica, "Ubuntu"), "Ubuntu");
    assert_eq!(
        form_font_name(&FormFont::Times, "Ubuntu"),
        "Times New Roman"
    );
    assert_eq!(
        form_font_name(&FormFont::Other("Ab".into()), "Ubuntu"),
        "Ubuntu"
    );
}

#[test]
fn check_boxes_and_marks() {
    let all = vec![(1, field("Ok", FieldKind::Check { on: "Yes".into() }))];
    let ok = apply(&all, |p| {
        if let KindProps::Check { on, mark } = &mut p.kind {
            *on = "Áno".into();
            *mark = MarkStyle::Cross;
        }
    })
    .unwrap();
    let f = after(&ok, 0);
    assert!(matches!(&f.kind, FieldKind::Check { on } if on == "Áno"));
    assert_eq!(f.design.caption, "8");
    assert_eq!(MarkStyle::of("8", false), MarkStyle::Cross);
    assert_eq!(MarkStyle::of("", true), MarkStyle::Dot);
    assert_eq!(MarkStyle::of("zzz", false), MarkStyle::Tick);
}

#[test]
fn several_fields_take_the_look_and_only_what_was_changed() {
    let mut a = text("A");
    a.design = Arc::new(FieldDesign {
        border: Some([1, 2, 3]),
        align: 1,
        ..FieldDesign::default()
    });
    let b = with_group(combo("B"), 8);
    let all = vec![(1, a.clone()), (2, b.clone())];
    let before = Props::of(&a);
    let mut now = before.clone();
    now.color = [9, 9, 9];
    now.required = true;
    let changes = props_changes(&before, &now, &all, &all, "Ubuntu").unwrap();
    assert_eq!(changes.len(), 2);
    let (fa, fb) = (after(&changes, 0), after(&changes, 1));
    assert_eq!(fa.design.color, [9, 9, 9]);
    assert!(fa.required && fb.required);
    // What was not changed is not touched: the border and the alignment of the second stay.
    assert_eq!(fa.design.border, Some([1, 2, 3]));
    assert_eq!(fb.design.border, None);
    assert_eq!(fb.design.align, 0);
    // Nothing changed, nothing to do.
    assert_eq!(
        props_changes(&before, &before, &all, &all, "x"),
        Ok(Vec::new())
    );
}
