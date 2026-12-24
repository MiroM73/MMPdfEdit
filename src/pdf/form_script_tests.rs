//! Tests of reading the scripts of fields (#78).

use lopdf::{Document, Object, Stream, dictionary};

use super::*;

const NUMBER: &str = "AFNumber_Format(2, 0, 0, 0, \"\", true)";

#[test]
fn the_known_calls_are_read() {
    let format = parse_format("AFNumber_Format(2, 2, 1, 0, \" \\u20ac\", false);", false);
    assert_eq!(
        format,
        Some(Format::Number(NumberFormat {
            decimals: 2,
            separators: 2,
            negative: 1,
            currency: " €".into(),
            prepend: false,
        }))
    );
    for (script, currency) in [
        ("AFNumber_Format(0,1,2,7,'\\044',1)", "$"),
        (
            "  AFNumber_Format ( +2 , 0 , 3 , -1 , \"\\xA3\" , 0 ) ;  \r\n",
            "£",
        ),
        (
            "AFNumber_Format(10, 4, 0, 0, \"\\\"\\'\\\\\\t\", true)",
            "\"'\\\t",
        ),
    ] {
        let Some(Format::Number(number)) = parse_format(script, false) else {
            panic!("{script}");
        };
        assert_eq!(number.currency, currency, "{script}");
    }
    assert!(parse_format("AFNumber_Keystroke(2,0,0,0,\"\",true)", true).is_some());
    assert_eq!(
        parse_format("AFDate_FormatEx(\"dd.mm.yyyy\")", false),
        Some(Format::Date("dd.mm.yyyy".into()))
    );
    assert!(parse_format("AFDate_KeystrokeEx('m/d/yy');", true).is_some());
    for (script, op) in [
        (
            "AFSimple_Calculate(\"SUM\", new Array(\"a\", \"b.c\"));",
            CalcOp::Sum,
        ),
        (
            "AFSimple_Calculate(\"PRD\", [\"a\",\"b.c\"])",
            CalcOp::Product,
        ),
        ("AFSimple_Calculate('AVG', 'a, b.c')", CalcOp::Average),
        (
            "AFSimple_Calculate(\"MIN\",new  Array( 'a' , 'b.c' ))",
            CalcOp::Minimum,
        ),
        (
            "AFSimple_Calculate(\"MAX\", [\"a\", \"b.c\"]);\n",
            CalcOp::Maximum,
        ),
    ] {
        let fields = vec!["a".to_owned(), "b.c".to_owned()];
        assert_eq!(
            parse_calculation(script),
            Some(Calculation { op, fields }),
            "{script}"
        );
    }
}

#[test]
fn anything_else_is_not_guessed() {
    let formats = [
        "",
        "AFNumber_Format",
        "AFNumber_Format(2, 0, 0, 0, \"\")",
        "AFNumber_Format(2, 0, 0, 0, \"\", true, 1)",
        "AFNumber_Format(11, 0, 0, 0, \"\", true)",
        "AFNumber_Format(-1, 0, 0, 0, \"\", true)",
        "AFNumber_Format(2, 5, 0, 0, \"\", true)",
        "AFNumber_Format(2, 0, 4, 0, \"\", true)",
        "AFNumber_Format(2.5, 0, 0, 0, \"\", true)",
        "AFNumber_Format(2, 0, 0, 0, \"\", 2)",
        "AFNumber_Format(2, 0, 0, 0, cur, true)",
        "AFNumber_Format(2, 0, 0, 0, \"a\" + \"b\", true)",
        "AFNumber_Format(2, 0, 0, 0, \"\", true,)",
        "AFNumber_Format(2, 0, 0, 0, \"\\q\", true)",
        "AFNumber_Format(2, 0, 0, 0, \"\n\", true)",
        "AFNumber_Format(2, 0, 0, 0, \"x, true)",
        "AFNumber_Format(2, 0, 0, 0, \"\", true);;",
        "AFNumber_Format(2, 0, 0, 0, \"\", true); app.alert(1)",
        "AFNumber_Format(2, 0, 0, 0, \"\", true) // no",
        "/* no */ AFNumber_Format(2, 0, 0, 0, \"\", true)",
        "x = AFNumber_Format(2, 0, 0, 0, \"\", true)",
        "AFNumber_Keystroke(2, 0, 0, 0, \"\", true)",
        "AFDate_FormatEx(\"d of m\")",
        "AFDate_FormatEx(2)",
        "AFDate_Format(\"dd\")",
    ];
    for script in formats {
        assert_eq!(parse_format(script, false), None, "{script:?}");
    }
    assert_eq!(parse_format(NUMBER, true), None, "the format call under /K");
    let calculations = [
        "AFSimple_Calculate(\"sum\", [\"a\"])",
        "AFSimple_Calculate(\"SUB\", [\"a\"])",
        "AFSimple_Calculate(\"SUM\", [])",
        "AFSimple_Calculate(\"SUM\", new Array())",
        "AFSimple_Calculate(\"SUM\", [\"\"])",
        "AFSimple_Calculate(\"SUM\", \"a,\")",
        "AFSimple_Calculate(\"SUM\", [\"a\",])",
        "AFSimple_Calculate(\"SUM\", [a])",
        "AFSimple_Calculate(\"SUM\", new Object(\"a\"))",
        "AFSimple_Calculate(\"SUM\", fields)",
        "AFSimple_Calculate(\"SUM\")",
        "event.value = AFSimple_Calculate(\"SUM\", [\"a\"])",
        "event.value = this.getField(\"a\").value * 2",
    ];
    for script in calculations {
        assert_eq!(parse_calculation(script), None, "{script:?}");
    }
}

fn action(script: Object) -> Object {
    dictionary! { "S" => "JavaScript", "JS" => script }.into()
}

fn js(script: &str) -> Object {
    action(Object::string_literal(script))
}

#[test]
fn the_script_is_read_from_a_string_or_a_stream() {
    let mut doc = Document::with_version("1.7");
    let mut utf16 = vec![0xfe, 0xff];
    utf16.extend(NUMBER.encode_utf16().flat_map(u16::to_be_bytes));
    let stream = doc.add_object(Stream::new(dictionary! {}, NUMBER.as_bytes().to_vec()));
    let mut packed = Stream::new(
        dictionary! {},
        format!("{NUMBER}{}", " ".repeat(500)).into_bytes(),
    );
    packed.compress().unwrap();
    let packed = doc.add_object(packed);
    for script in [
        Object::string_literal(NUMBER),
        Object::String(utf16, StringFormat::Hexadecimal),
        stream.into(),
        packed.into(),
    ] {
        let widget = dictionary! { "AA" => dictionary! { "F" => action(script) } };
        let found = read(&doc, &widget, None).expect("a script");
        assert!(found.format.known().is_some(), "{found:?}");
    }
    let long = format!("{NUMBER}{}", " ".repeat(MAX_SCRIPT));
    let with_next = dictionary! {
        "S" => "JavaScript", "JS" => Object::string_literal(NUMBER), "Next" => js(NUMBER),
    };
    let other = dictionary! { "S" => "Named", "JS" => Object::string_literal(NUMBER) };
    for bad in [js(&long), with_next.into(), other.into(), Object::Null] {
        let widget = dictionary! { "AA" => dictionary! { "F" => bad } };
        assert_eq!(read(&doc, &widget, None).unwrap().format, Script::Unknown);
    }
}

#[test]
fn the_widget_and_its_node_have_to_say_the_same() {
    let doc = Document::with_version("1.7");
    let with = |key: &str, script: &str| {
        let mut actions = lopdf::Dictionary::new();
        actions.set(key, js(script));
        dictionary! { "AA" => actions }
    };
    let number = with("F", NUMBER);
    let same = read(&doc, &number, Some(&number)).unwrap();
    assert!(same.format.known().is_some());
    let other = with("F", "AFNumber_Format(1, 0, 0, 0, \"\", true)");
    assert!(
        read(&doc, &number, Some(&other))
            .unwrap()
            .format
            .is_unknown()
    );
    let validate = with("V", "x()");
    let both = read(&doc, &number, Some(&validate)).unwrap();
    assert!(both.validate_unknown && both.format.known().is_some() && both.any_unknown());
    // Only actions about the value make scripts.
    assert_eq!(read(&doc, &with("E", "x()"), None), None);
}

/// A form with two fields `a` and `total`; `total` calculates `a` and is in `/CO`.
struct Form {
    doc: Document,
    total: ObjectId,
    catalog: ObjectId,
    acro: ObjectId,
}

fn form() -> Form {
    let mut doc = Document::with_version("1.7");
    let keystroke = doc.add_object(js("AFNumber_Keystroke(2, 0, 0, 0, \"\", true)"));
    let a = doc.add_object(dictionary! {
        "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("a"),
        "AA" => dictionary! {
            "F" => js(NUMBER),
            "K" => keystroke,
        },
    });
    let total = doc.add_object(dictionary! {
        "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("total"),
        "AA" => dictionary! { "C" => js("AFSimple_Calculate(\"SUM\", [\"a\"])") },
    });
    let acro = doc.add_object(dictionary! {
        "Fields" => vec![a.into(), total.into()],
        "CO" => vec![total.into()],
    });
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "AcroForm" => acro });
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Annots" => vec![a.into(), total.into()],
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    set(&mut doc, catalog, "Pages", pages);
    for id in [a, total] {
        set(
            &mut doc,
            id,
            "Rect",
            vec![0.into(), 0.into(), 10.into(), 10.into()] as Vec<Object>,
        );
    }
    doc.trailer.set("Root", catalog);
    Form {
        doc,
        total,
        catalog,
        acro,
    }
}

fn set(doc: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) {
    doc.get_object_mut(id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(key, value);
}

#[test]
fn a_form_whose_scripts_are_all_run_has_none_to_tell_of() {
    let f = form();
    assert!(!has_unrun_scripts(&f.doc));
    assert_eq!(order_map(&f.doc).get(&f.total), Some(&0));
}

#[test]
fn every_script_that_is_not_run_is_told_of() {
    type Change = fn(&mut Form);
    let changes: [(&str, Change); 14] = [
        ("document JavaScript", |f| {
            set(
                &mut f.doc,
                f.catalog,
                "Names",
                dictionary! { "JavaScript" => Object::Null },
            )
        }),
        ("catalog actions", |f| {
            set(&mut f.doc, f.catalog, "AA", dictionary! {})
        }),
        ("open action", |f| {
            set(&mut f.doc, f.catalog, "OpenAction", js("x()"))
        }),
        ("page actions", |f| {
            f.doc.add_object(dictionary! {
                "Type" => "Page", "AA" => dictionary! { "O" => js("x()") },
            });
        }),
        ("button action", |f| {
            f.doc
                .add_object(dictionary! { "Subtype" => "Widget", "A" => js("x()") });
        }),
        ("another key", |f| {
            set(
                &mut f.doc,
                f.total,
                "AA",
                dictionary! { "Fo" => js(NUMBER) },
            )
        }),
        ("validate", |f| {
            set(&mut f.doc, f.total, "AA", dictionary! { "V" => js("x()") })
        }),
        ("an unknown script", |f| {
            set(&mut f.doc, f.total, "AA", dictionary! { "C" => js("x()") })
        }),
        ("calculation outside /CO", |f| {
            set(&mut f.doc, f.acro, "CO", Vec::<Object>::new())
        }),
        ("/CO names a field without calculation", |f| {
            let other = f.doc.add_object(dictionary! {});
            set(&mut f.doc, f.acro, "CO", vec![f.total.into(), other.into()]);
        }),
        ("a calculated field that is no text", |f| {
            set(&mut f.doc, f.total, "FT", "Ch")
        }),
        ("a hidden calculated field", |f| {
            set(&mut f.doc, f.total, "F", 2)
        }),
        ("actions on a node without widgets", |f| {
            f.doc
                .add_object(dictionary! { "AA" => dictionary! { "C" => js(NUMBER) } });
        }),
        ("an action nobody names", |f| {
            f.doc.add_object(js("x()"));
        }),
    ];
    for (what, change) in changes {
        let mut f = form();
        change(&mut f);
        assert!(has_unrun_scripts(&f.doc), "{what}");
    }
}
