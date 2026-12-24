//! Tests of the calculation of fields (#78), over widgets alone.

use std::sync::Arc;

use super::*;
use crate::pdf::field_design::FieldDesign;
use crate::pdf::form_script::{FieldScripts, Script};
use crate::pdf::text::TextRect;

const TEXT: FieldKind = FieldKind::Text {
    multiline: false,
    password: false,
    comb: false,
    max_len: None,
};

fn field(key: u64, name: &str, kind: FieldKind, value: &str) -> Field {
    Field {
        page: 0,
        rect: TextRect {
            x0: 0.0,
            y0: 0.0,
            x1: 20.0,
            y1: 20.0,
        },
        name: name.into(),
        group: key,
        kind,
        value: value.into(),
        selected: Vec::new(),
        checked: false,
        font: String::new(),
        default: Vec::new(),
        required: false,
        export: None,
        design: Default::default(),
        tab: None,
    }
}

fn input(key: u64, name: &str, value: &str) -> Group {
    vec![(key, field(key, name, TEXT, value), Access::Full)]
}

fn scripted(scripts: FieldScripts) -> Arc<FieldDesign> {
    Arc::new(FieldDesign {
        scripts: Some(Arc::new(scripts)),
        ..FieldDesign::default()
    })
}

/// A field calculated from `sources`, at `order` of `/CO`.
fn total(key: u64, name: &str, op: CalcOp, sources: &[&str], order: u32) -> Group {
    let mut group = input(key, name, "");
    group[0].1.design = scripted(FieldScripts {
        calculate: Script::Known(Calculation {
            op,
            fields: sources.iter().map(|s| (*s).to_owned()).collect(),
        }),
        order: Some(order),
        ..FieldScripts::default()
    });
    group
}

fn set(groups: &[Group], key: u64, value: &str) -> Vec<Change> {
    let (key, field, _) = groups
        .iter()
        .flatten()
        .find(|w| w.0 == key)
        .expect("the widget");
    vec![Change {
        key: Some(*key),
        after: Some(Annot::Field(Field {
            value: value.into(),
            ..field.clone()
        })),
    }]
}

/// The values after the change of `key` to `value`: those of the other widgets that changed.
fn run(groups: &[Group], key: u64, value: &str) -> Vec<(u64, String)> {
    let changes = with_calculations(groups, set(groups, key, value), &|_| "F".into());
    assert_eq!(changes[0].key, Some(key));
    changes[1..]
        .iter()
        .map(|c| match &c.after {
            Some(Annot::Field(f)) => {
                assert_eq!(f.font, "F");
                (c.key.unwrap(), f.value.clone())
            }
            other => panic!("{other:?}"),
        })
        .collect()
}

fn got(pairs: &[(u64, &str)]) -> Vec<(u64, String)> {
    pairs.iter().map(|&(k, v)| (k, v.to_owned())).collect()
}

#[test]
fn a_chain_is_calculated_in_the_order_of_the_file() {
    let groups = [
        input(1, "price", "2,5"),
        input(2, "count", "1"),
        total(4, "grand", CalcOp::Sum, &["line", "price"], 1),
        total(3, "line", CalcOp::Product, &["price", "count"], 0),
    ];
    assert_eq!(run(&groups, 2, "4"), got(&[(3, "10"), (4, "12.5")]));
    // In the other order the grand total reads the old line total.
    let groups = [
        input(1, "price", "2"),
        total(3, "line", CalcOp::Product, &["price"], 1),
        total(4, "grand", CalcOp::Sum, &["line"], 0),
    ];
    assert_eq!(run(&groups, 1, "4"), got(&[(3, "4")]));
}

#[test]
fn only_what_depends_on_the_change_is_calculated() {
    let groups = [
        input(1, "a", "1"),
        input(2, "b", "1"),
        total(3, "of_a", CalcOp::Sum, &["a"], 0),
        total(4, "of_b", CalcOp::Sum, &["b"], 1),
    ];
    assert_eq!(run(&groups, 1, "5"), got(&[(3, "5")]));
    // Nothing changes: nothing is calculated.
    assert_eq!(run(&groups, 1, "1"), got(&[]));
}

#[test]
fn the_functions_and_blanks() {
    for (op, result) in [
        (CalcOp::Sum, "4"),
        (CalcOp::Product, "0"),
        (CalcOp::Average, "1.333333"),
        (CalcOp::Minimum, "-2"),
        (CalcOp::Maximum, "6"),
    ] {
        let groups = [
            input(1, "a", "0"),
            input(2, "b", "abc"),
            input(3, "c", "-2"),
            total(4, "t", op, &["a", "b", "c"], 0),
        ];
        assert_eq!(run(&groups, 1, "6"), got(&[(4, result)]), "{op:?}");
    }
    assert_eq!(result_text(-0.0000001).as_deref(), Some("0"));
    assert_eq!(result_text(0.1 + 0.2).as_deref(), Some("0.3"));
    assert_eq!(result_text(1e21).as_deref(), Some("1000000000000000000000"));
    assert_eq!(result_text(f64::INFINITY), None);
}

#[test]
fn a_name_above_fields_takes_all_below_it_once_per_field() {
    let mut two = input(2, "total.b", "3");
    let mut second = two[0].clone();
    second.0 = 7;
    two.push(second);
    let groups = [
        input(1, "total.a", "1"),
        two,
        input(3, "totals", "100"),
        total(4, "sum", CalcOp::Sum, &["total"], 0),
        // It never reads itself.
        total(5, "total.sum", CalcOp::Sum, &["total.a", "total"], 1),
    ];
    assert_eq!(run(&groups, 1, "2"), got(&[(4, "5"), (5, "7")]));
}

#[test]
fn checked_buttons_count_with_their_export_value() {
    let check = |key, name: &str, export: Option<&str>| {
        let mut f = field(key, name, FieldKind::Check { on: "7".into() }, "");
        f.export = export.map(str::to_owned);
        vec![(key, f, Access::Full)]
    };
    let groups = [
        check(1, "a", Some("2.5")),
        check(2, "b", None),
        total(3, "t", CalcOp::Sum, &["a", "b"], 0),
    ];
    let click = |groups: &[Group], key: u64| {
        let w = groups.iter().flatten().find(|w| w.0 == key).unwrap();
        let after = Field {
            checked: true,
            ..w.1.clone()
        };
        let change = Change {
            key: Some(key),
            after: Some(Annot::Field(after)),
        };
        let all = with_calculations(groups, vec![change], &|_| "F".into());
        match &all.last().unwrap().after {
            Some(Annot::Field(f)) => f.value.clone(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(click(&groups, 1), "2.5");
    assert_eq!(click(&groups, 2), "7");
}

#[test]
fn a_cycle_gets_one_pass() {
    let groups = [
        input(1, "in", "1"),
        total(2, "x", CalcOp::Sum, &["in", "y"], 0),
        total(3, "y", CalcOp::Sum, &["x"], 1),
    ];
    assert_eq!(run(&groups, 1, "2"), got(&[(2, "2"), (3, "2")]));
}

#[test]
fn what_cannot_be_sure_stays_and_so_does_what_reads_it() {
    let with = |change: &dyn Fn(&mut Group)| {
        let mut line = total(2, "line", CalcOp::Sum, &["a"], 0);
        change(&mut line);
        [
            input(1, "a", "1"),
            line,
            total(3, "grand", CalcOp::Sum, &["line", "a"], 1),
            total(4, "other", CalcOp::Sum, &["a"], 2),
        ]
    };
    let design = |g: &mut Group, edit: &dyn Fn(&mut FieldDesign)| {
        edit(Arc::make_mut(&mut g[0].1.design));
    };
    let scripts = |g: &mut Group, edit: &dyn Fn(&mut FieldScripts)| {
        design(g, &|d| edit(Arc::make_mut(d.scripts.as_mut().unwrap())));
    };
    type Spoil<'a> = (&'a str, &'a dyn Fn(&mut Group));
    let changes: [Spoil; 9] = [
        ("unknown format", &|g| {
            scripts(g, &|s| s.format = Script::Unknown)
        }),
        ("validate", &|g| scripts(g, &|s| s.validate_unknown = true)),
        ("not in /CO", &|g| scripts(g, &|s| s.order = None)),
        ("unknown calculation", &|g| {
            scripts(g, &|s| s.calculate = Script::Unknown)
        }),
        ("a value of another kind", &|g| {
            design(g, &|d| d.foreign_value = true)
        }),
        ("locked", &|g| {
            design(g, &|d| {
                d.locked = Some(crate::pdf::field_lock::Blocked::Unclear)
            })
        }),
        ("no permission", &|g| g[0].2 = Access::View),
        ("too short", &|g| {
            g[0].1.kind = FieldKind::Text {
                multiline: false,
                password: false,
                comb: false,
                max_len: Some(0),
            }
        }),
        ("a source that is not there", &|g| {
            scripts(g, &|s| {
                s.calculate = Script::Known(Calculation {
                    op: CalcOp::Sum,
                    fields: vec!["a".into(), "nothing".into()],
                })
            })
        }),
    ];
    for (what, change) in changes {
        assert_eq!(run(&with(change), 1, "5"), got(&[(4, "5")]), "{what}");
    }
    // A read-only field is calculated: the flag alone makes it `View`.
    let read_only = with(&|g| {
        design(g, &|d| d.read_only = true);
        g[0].2 = Access::View;
    });
    assert_eq!(
        run(&read_only, 1, "5"),
        got(&[(2, "5"), (3, "10"), (4, "5")])
    );
}

#[test]
fn a_source_with_an_unknown_format_does_not_block() {
    let mut a = input(1, "a", "1");
    a[0].1.design = scripted(FieldScripts {
        format: Script::Unknown,
        validate_unknown: true,
        ..FieldScripts::default()
    });
    let groups = [a, total(2, "t", CalcOp::Sum, &["a"], 0)];
    assert_eq!(run(&groups, 1, "3"), got(&[(2, "3")]));
}

#[test]
fn a_source_whose_value_cannot_be_read_blocks_the_total_and_what_reads_it() {
    let mut b = input(2, "b", "");
    Arc::make_mut(&mut b[0].1.design).foreign_value = true;
    let groups = [
        input(1, "a", "1"),
        b,
        total(3, "t", CalcOp::Sum, &["a", "b"], 0),
        total(4, "grand", CalcOp::Sum, &["t"], 1),
        total(5, "other", CalcOp::Sum, &["a"], 2),
    ];
    assert_eq!(run(&groups, 1, "3"), got(&[(5, "3")]));
}

#[test]
fn a_total_the_changes_already_name_gets_one_change() {
    let groups = [input(1, "a", "1"), total(2, "t", CalcOp::Sum, &["a"], 0)];
    let mut changes = set(&groups, 1, "3");
    changes.extend(set(&groups, 2, "999"));
    let all = with_calculations(&groups, changes, &|_| "F".into());
    assert_eq!(all.len(), 2);
    let Some(Annot::Field(total)) = &all[1].after else {
        panic!();
    };
    assert_eq!(total.value, "3");
}
