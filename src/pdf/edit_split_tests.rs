//! Split Document and Merge Files (#105).

use lopdf::{Dictionary, Document, Object, Permissions, Stream, dictionary};

use super::insert_tests::text_of;
use super::merge::Merger;
use super::split::{by_size, every, from_starts, ranges};
use super::tests::saved;
use super::*;
use crate::print::RangeError;
use crate::splitmerge::{
    InputError, MergeError, MergeInput, MergeOptions, Progress, merge, page_count,
};

/// Five pages (`PART-1` … `PART-5`), a comment on page 2, and bookmarks: "Start" → page 2 with
/// "Inside" → page 3 below it, "Web" (an address), and "Last: <end>" → page 4.
fn book() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let pages: Vec<ObjectId> = (0..5).map(|_| doc.new_object_id()).collect();
    let comment = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("on two"), "P" => pages[1],
    });
    for (n, &page) in pages.iter().enumerate() {
        let body = format!("BT /F1 24 Tf 20 100 Td (PART-{}) Tj ET", n + 1);
        let content = doc.add_object(Stream::new(Dictionary::new(), body.into_bytes()));
        let mut dict = dictionary! {
            "Type" => "Page", "Parent" => root, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        };
        if n == 1 {
            dict.set("Annots", vec![comment.into()]);
        }
        doc.objects.insert(page, dict.into());
    }
    let kids: Vec<Object> = pages.iter().map(|&p| p.into()).collect();
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 5, "Kids" => kids }.into(),
    );
    let outlines = doc.new_object_id();
    let [start, inside, web, last] = [(); 4].map(|()| doc.new_object_id());
    let dest = |page: usize| Object::Array(vec![pages[page].into(), "Fit".into()]);
    doc.objects.insert(
        start,
        dictionary! {
            "Title" => Object::string_literal("Start"), "Parent" => outlines, "Next" => web,
            "First" => inside, "Last" => inside, "Count" => 1, "Dest" => dest(1),
        }
        .into(),
    );
    doc.objects.insert(
        inside,
        dictionary! {
            "Title" => Object::string_literal("Inside"), "Parent" => start, "Dest" => dest(2),
        }
        .into(),
    );
    doc.objects.insert(
        web,
        dictionary! {
            "Title" => Object::string_literal("Web"), "Parent" => outlines, "Prev" => start,
            "Next" => last,
            "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.org") },
        }
        .into(),
    );
    doc.objects.insert(
        last,
        dictionary! {
            "Title" => Object::string_literal("Last: <end>"), "Parent" => outlines, "Prev" => web,
            "Dest" => dest(3),
        }
        .into(),
    );
    doc.objects.insert(
        outlines,
        dictionary! { "Type" => "Outlines", "First" => start, "Last" => last, "Count" => 4 }.into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => root, "Outlines" => outlines,
    });
    doc.trailer.set("Root", catalog);
    saved(doc)
}

fn pages_of(parts: &[Part]) -> Vec<Vec<usize>> {
    parts.iter().map(|p| p.pages.clone()).collect()
}

/// The titles of the outline with the page (from 1) each leads to, indented by level.
fn bookmarks(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let slots = doc
        .get_pages()
        .into_values()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let tree = outline_io::read_with_base(&doc, &slots, doc.get_pages().len()).0;
    fn walk(tree: &[outline::OutlineNode], level: usize, out: &mut Vec<String>) {
        for node in tree {
            let target = match node.target {
                outline::OutlineTarget::Page { slot, .. } => (slot + 1).to_string(),
                outline::OutlineTarget::Kept => "kept".into(),
                _ => "-".into(),
            };
            out.push(format!("{}{} {target}", " ".repeat(level), node.title));
            walk(&node.children, level + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(&tree, 0, &mut out);
    out
}

/// The text of every page as PDFium reads it; `None` without PDFium.
fn texts(bytes: &[u8], password: Option<&str>) -> Option<Vec<String>> {
    let count = Document::load_mem(bytes).unwrap().get_pages().len();
    (0..count).map(|p| text_of(bytes, password, p)).collect()
}

fn merged(files: &[Vec<u8>], keep: bool, per_file: bool) -> Vec<u8> {
    let mut merger = Merger::new(keep, per_file);
    for (n, bytes) in files.iter().enumerate() {
        let source = Source::open(bytes, None).unwrap();
        let pages: Vec<usize> = (0..source.count()).collect();
        merger
            .add(&source, &pages, &format!("file {}", n + 1))
            .unwrap();
    }
    merger.finish().unwrap()
}

#[test]
fn the_plans() {
    assert_eq!(pages_of(&every(5, 2)), [vec![0, 1], vec![2, 3], vec![4]]);
    assert_eq!(pages_of(&every(2, usize::MAX)), [vec![0, 1]]);
    assert_eq!(
        pages_of(&ranges("1-2; 5, 3 ;", 5).unwrap()),
        [vec![0, 1], vec![4, 2]]
    );
    assert_eq!(ranges(" ; ", 5), Err(PlanError::Range(RangeError::Empty)));
    assert!(matches!(ranges("1;9", 5), Err(PlanError::Range(_))));
    let starts = vec![
        (3, "c".to_owned()),
        (1, "a".to_owned()),
        (1, "b".to_owned()),
        (9, "x".into()),
    ];
    let parts = from_starts(starts, 5).unwrap();
    assert_eq!(pages_of(&parts), [vec![0], vec![1, 2], vec![3, 4]]);
    let titles: Vec<&str> = parts.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(titles, ["", "a", "c"]);
    assert_eq!(from_starts(Vec::new(), 5), Err(PlanError::NoBookmarks));
}

#[test]
fn files_of_a_size() {
    let font = ((1, 0), 50);
    let page = |id: u32, bytes: u64| vec![((id, 0), bytes), font];
    // The font counts once per file.
    let pages = [page(2, 40), page(3, 40), page(4, 200), page(5, 10)];
    assert_eq!(
        pages_of(&by_size(&pages, 130)),
        [vec![0, 1], vec![2], vec![3]]
    );
    assert_eq!(pages_of(&by_size(&pages, 1)).len(), 4);
    assert_eq!(pages_of(&by_size(&pages, u64::MAX)), [vec![0, 1, 2, 3]]);
}

#[test]
fn the_names_of_the_parts() {
    let part = |title: &str| Part {
        pages: vec![0],
        title: title.into(),
    };
    let parts: Vec<Part> = (0..10).map(|_| part("")).collect();
    let names = part_names("{name} - {n}", "book", &parts);
    assert_eq!(names[0], "book - 01.pdf");
    assert_eq!(names[9], "book - 10.pdf");
    // Without a number the parts are still told apart, whatever the case.
    let parts = [part("A/B: c?"), part("a_b_ c_"), part(""), part("{n}")];
    assert_eq!(
        part_names("{title}", "book", &parts),
        ["A_B_ c_.pdf", "a_b_ c_ (2).pdf", "part.pdf", "{n}.pdf"]
    );
    assert_eq!(part_names("con", "x", &parts[..1]), ["_con.pdf"]);
    assert_eq!(part_names("Com3.x", "x", &parts[..1]), ["_Com3.x.pdf"]);
    assert_eq!(part_names("..\\ .. ", "x", &parts[..1]), [".._.pdf"]);
    assert_eq!(part_names(&"x".repeat(500), "x", &parts[..1])[0].len(), 154);
}

#[test]
fn a_split_keeps_the_pages_and_only_the_bookmarks_of_each_part() {
    let base = book();
    let splitter = Splitter::open(&base, None).unwrap();
    assert_eq!(splitter.count(), 5);
    let parts = splitter.plan(&SplitBy::Bookmarks).unwrap();
    assert_eq!(pages_of(&parts), [vec![0], vec![1, 2], vec![3, 4]]);
    assert_eq!(parts[2].title, "Last: <end>");
    let files: Vec<Vec<u8>> = parts
        .iter()
        .map(|p| splitter.part(&p.pages).unwrap())
        .collect();
    assert_eq!(bookmarks(&files[0]), ["Web kept"]);
    assert_eq!(bookmarks(&files[1]), ["Start 1", " Inside 2", "Web kept"]);
    assert_eq!(bookmarks(&files[2]), ["Web kept", "Last: <end> 1"]);
    // A bookmark whose child is in the part stays, without its own target.
    let third = splitter.part(&[2]).unwrap();
    assert_eq!(bookmarks(&third), ["Start -", " Inside 1", "Web kept"]);
    if let Some(all) = texts(&files[1], None) {
        assert!(
            all[0].contains("PART-2") && all[1].contains("PART-3"),
            "{all:?}"
        );
    }
    assert_eq!(splitter.plan(&SplitBy::Every(0)), Err(PlanError::Zero));
    assert_eq!(splitter.plan(&SplitBy::Size(u64::MAX)).unwrap().len(), 1);
    assert_eq!(splitter.plan(&SplitBy::Size(1)).unwrap().len(), 5);
}

#[test]
fn splitting_then_merging_gives_the_pages_again() {
    let base = book();
    let splitter = Splitter::open(&base, None).unwrap();
    let files: Vec<Vec<u8>> = splitter
        .plan(&SplitBy::Every(2))
        .unwrap()
        .iter()
        .map(|p| splitter.part(&p.pages).unwrap())
        .collect();
    assert_eq!(files.len(), 3);
    let out = merged(&files, true, false);
    assert_eq!(Document::load_mem(&out).unwrap().get_pages().len(), 5);
    if let (Some(before), Some(after)) = (texts(&base, None), texts(&out, None)) {
        assert_eq!(before, after);
    }
    // Web bookmarks are carried by Merge (#145), one from every part; "Start" is in two parts (its
    // child is in the second).
    assert_eq!(
        bookmarks(&out),
        [
            "Start 2",
            "Web kept",
            "Start -",
            " Inside 3",
            "Web kept",
            "Last: <end> 4",
            "Web kept"
        ]
    );
}

#[test]
fn merge_keeps_bookmarks_and_comments_and_can_add_one_per_file() {
    let base = book();
    let two = [base.clone(), base.clone()];
    assert_eq!(
        bookmarks(&merged(&two, true, false)),
        [
            "Start 2",
            " Inside 3",
            "Web kept",
            "Last: <end> 4",
            "Start 7",
            " Inside 8",
            "Web kept",
            "Last: <end> 9"
        ]
    );
    assert_eq!(
        bookmarks(&merged(&two, false, true)),
        ["file 1 1", "file 2 6"]
    );
    assert_eq!(
        bookmarks(&merged(&two[..1], true, true)),
        [
            "file 1 1",
            " Start 2",
            "  Inside 3",
            " Web kept",
            " Last: <end> 4"
        ]
    );
    assert!(bookmarks(&merged(&two, false, false)).is_empty());
    let out = merged(&two, false, false);
    let doc = Document::load_mem(&out).unwrap();
    let comments = doc
        .get_pages()
        .into_values()
        .filter(|&page| doc.get_dictionary(page).unwrap().has(b"Annots"))
        .count();
    assert_eq!(comments, 2);
    // Pages in the order asked.
    let source = Source::open(&base, None).unwrap();
    let mut merger = Merger::new(true, false);
    merger.add(&source, &[3, 1], "a").unwrap();
    let out = merger.finish().unwrap();
    assert_eq!(bookmarks(&out), ["Start 2", "Web kept", "Last: <end> 1"]);
    assert_eq!(
        Merger::new(true, true).finish(),
        Err(EditError::NoSuchTarget)
    );
}

#[test]
fn an_encrypted_source_asks_for_its_password_and_the_parts_stay_encrypted() {
    let security = Security::Change(SecurityChange {
        current_owner: String::new(),
        new: Some(NewSecurity {
            open: "heslo".into(),
            owner: "majitel".into(),
            permissions: Permissions::all(),
        }),
    });
    let locked = clean_with(&book(), None, None, &security).unwrap().bytes;
    assert_eq!(
        Splitter::open(&locked, None).err(),
        Some(EditError::Encrypted)
    );
    assert_eq!(
        Source::open(&locked, None).err(),
        Some(EditError::Encrypted)
    );
    let splitter = Splitter::open(&locked, Some("heslo")).unwrap();
    assert!(splitter.may_assemble());
    let part = splitter.part(&[1, 2]).unwrap();
    assert_eq!(
        Source::open(&part, None).err(),
        Some(EditError::Encrypted),
        "the part is protected as the document is"
    );
    let source = Source::open(&part, Some("heslo")).unwrap();
    let mut merger = Merger::new(true, false);
    merger.add(&source, &[0, 1], "part").unwrap();
    let out = merger.finish().unwrap();
    if let Some(all) = texts(&out, None) {
        assert!(
            all[0].contains("PART-2") && all[1].contains("PART-3"),
            "{all:?}"
        );
    }
    let forbidding = Security::Change(SecurityChange {
        current_owner: String::new(),
        new: Some(NewSecurity {
            open: String::new(),
            owner: "majitel".into(),
            permissions: Permissions::all() - Permissions::ASSEMBLABLE - Permissions::MODIFIABLE,
        }),
    });
    let owned = clean_with(&book(), None, None, &forbidding).unwrap().bytes;
    assert!(!Splitter::open(&owned, None).unwrap().may_assemble());
    assert!(!Source::open(&owned, None).unwrap().may_assemble());
    // Merge refuses it too, or one file merged alone would lose its protection.
    let path = std::env::temp_dir().join(format!("mmpdfedit-owned-{}.pdf", std::process::id()));
    std::fs::write(&path, &owned).unwrap();
    let input = MergeInput {
        path: path.clone(),
        ..MergeInput::default()
    };
    let refused = |e| matches!(e, InputError::Pdf(EditError::PagesForbidden));
    assert!(refused(page_count(&input).unwrap_err()));
    let merged = merge(
        &[input],
        MergeOptions::default(),
        &Progress::default(),
        &|| {},
    );
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(merged, Err(MergeError::Input(0, e)) if refused_ref(&e)));
}

fn refused_ref(error: &InputError) -> bool {
    matches!(error, InputError::Pdf(EditError::PagesForbidden))
}

/// A file whose permissions forbid assembling: the owner password allows it (#166).
#[test]
fn the_owner_password_allows_a_source_that_forbids_assembling() {
    let forbid = Permissions::all() - Permissions::ASSEMBLABLE - Permissions::MODIFIABLE;
    let content_of = |out: &[u8]| -> Vec<String> {
        let doc = Document::load_mem(out).unwrap();
        assert!(!doc.is_encrypted() && doc.encryption_state.is_none());
        doc.get_pages()
            .into_values()
            .map(|id| String::from_utf8_lossy(&doc.get_page_content(id)).into_owned())
            .collect()
    };
    // Opens freely: (file, owner password).
    let mut free = Vec::new();
    for aes256 in [false, true] {
        free.push((super::tests::encrypted(aes256, "", forbid), "owner"));
    }
    let security = |open: &str| {
        Security::Change(SecurityChange {
            current_owner: String::new(),
            new: Some(NewSecurity {
                open: open.into(),
                owner: "majitel".into(),
                permissions: forbid,
            }),
        })
    };
    free.push((
        clean_with(&book(), None, None, &security(""))
            .unwrap()
            .bytes,
        "majitel",
    ));
    for (bytes, owner) in &free {
        for none in [None, Some("")] {
            assert!(!Source::open(bytes, none).unwrap().may_assemble());
        }
        assert_eq!(
            Source::open(bytes, Some("wrong")).err(),
            Some(EditError::WrongPassword)
        );
        let source = Source::open(bytes, Some(owner)).unwrap();
        assert!(source.may_assemble());
        let mut merger = Merger::new(true, false);
        merger.add(&source, &[0, 1], "owned").unwrap();
        let out = merger.finish().unwrap();
        assert_eq!(content_of(&out).len(), 2);
        // The same file reads as before for the one who opened it.
        let _ = ImportSet::from_file(bytes, Some(owner), &[0]).unwrap();
    }
    let out = {
        let source = Source::open(&free[2].0, Some("majitel")).unwrap();
        let mut merger = Merger::new(true, false);
        merger.add(&source, &[1, 2], "owned").unwrap();
        merger.finish().unwrap()
    };
    let text = content_of(&out);
    assert!(
        text[0].contains("PART-2") && text[1].contains("PART-3"),
        "{text:?}"
    );

    // Needs a user password and forbids assembling.
    let mut locked = vec![(super::tests::encrypted(false, "heslo", forbid), "owner")];
    locked.push((super::tests::encrypted(true, "heslo", forbid), "owner"));
    locked.push((
        clean_with(&book(), None, None, &security("heslo"))
            .unwrap()
            .bytes,
        "majitel",
    ));
    for (bytes, owner) in &locked {
        assert_eq!(Source::open(bytes, None).err(), Some(EditError::Encrypted));
        assert!(!Source::open(bytes, Some("heslo")).unwrap().may_assemble());
        assert!(Source::open(bytes, Some(owner)).unwrap().may_assemble());
        assert_eq!(
            Source::open(bytes, Some("wrong")).err(),
            Some(EditError::WrongPassword)
        );
    }

    // A source that allows it behaves as before, whatever password comes along.
    let open = clean_with(&book(), None, None, &Security::Keep)
        .unwrap()
        .bytes;
    assert!(Source::open(&open, None).unwrap().may_assemble());
    assert!(
        Source::open(&open, Some("superfluous"))
            .unwrap()
            .may_assemble()
    );
    let allowed = super::tests::encrypted(true, "", Permissions::all());
    assert!(
        Source::open(&allowed, Some("superfluous"))
            .unwrap()
            .may_assemble()
    );
}

/// The window and the merge: `splitmerge::page_count` and `merge` take the owner password.
#[test]
fn merge_takes_the_owner_password_of_a_forbidding_file() {
    let forbid = Permissions::all() - Permissions::ASSEMBLABLE - Permissions::MODIFIABLE;
    let security = Security::Change(SecurityChange {
        current_owner: String::new(),
        new: Some(NewSecurity {
            open: String::new(),
            owner: "majitel".into(),
            permissions: forbid,
        }),
    });
    let owned = clean_with(&book(), None, None, &security).unwrap().bytes;
    let path = std::env::temp_dir().join(format!("mmpdfedit-owner-{}.pdf", std::process::id()));
    std::fs::write(&path, &owned).unwrap();
    let input = |password: Option<&str>| MergeInput {
        path: path.clone(),
        password: password.map(str::to_string),
        range: "2-3".into(),
    };
    let denied = |e: &InputError| matches!(e, InputError::Pdf(EditError::PagesForbidden));
    assert!(denied(&page_count(&input(None)).unwrap_err()));
    assert!(matches!(
        page_count(&input(Some("zle"))),
        Err(InputError::Pdf(EditError::WrongPassword))
    ));
    assert_eq!(page_count(&input(Some("majitel"))).unwrap(), 5);
    let run = |password| {
        merge(
            &[input(password)],
            MergeOptions::default(),
            &Progress::default(),
            &|| {},
        )
    };
    assert!(matches!(run(None), Err(MergeError::Input(0, e)) if denied(&e)));
    assert!(matches!(
        run(Some("zle")),
        Err(MergeError::Input(
            0,
            InputError::Pdf(EditError::WrongPassword)
        ))
    ));
    let out = run(Some("majitel")).unwrap();
    std::fs::remove_file(&path).unwrap();
    let doc = Document::load_mem(&out).unwrap();
    assert_eq!(doc.get_pages().len(), 2);
    assert!(doc.encryption_state.is_none());
}
