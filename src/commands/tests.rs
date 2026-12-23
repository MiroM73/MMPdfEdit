use super::*;
use std::collections::HashSet;

/// The order of `COMMANDS` is behaviour (shortcuts are consumed in it, the first command wins
/// a collision, the shortcuts window lists in it): the parts joined must keep it.
#[test]
fn the_commands_keep_their_order() {
    const IDS: [&str; 162] = [
        "file.open",
        "file.save",
        "file.save_as",
        "file.clean_copy",
        "edit.cut",
        "edit.copy",
        "edit.paste",
        "edit.delete",
        "protect.security",
        "protect.sanitize",
        "protect.owner_password",
        "protect.sign",
        "protect.signatures",
        "protect.redact_area",
        "protect.redact_text",
        "protect.redact_search",
        "protect.redact_apply",
        "protect.redact_remove",
        "convert.create_pdf",
        "convert.images",
        "convert.ocr",
        "convert.optimise",
        "convert.word",
        "convert.scan",
        "convert.enhance",
        "file.print",
        "file.recent",
        "file.close",
        "edit.undo",
        "edit.redo",
        "tool.typewriter",
        "tool.sticky_note",
        "tool.callout",
        "tool.attach",
        "tool.link",
        "link.add_urls",
        "tool.highlight",
        "tool.underline",
        "tool.strikeout",
        "tool.rectangle",
        "tool.oval",
        "tool.line",
        "tool.arrow",
        "tool.pencil",
        "tool.eraser",
        "tool.distance",
        "tool.perimeter",
        "tool.area",
        "tool.calibrate",
        "tool.stamp",
        "stamp.add_image",
        "comments.import",
        "comments.export",
        "comments.summary",
        "comments.print_summary",
        "comments.flatten",
        "tool.hand",
        "tool.select_text",
        "edit.select_page",
        "edit.select_all",
        "find.find",
        "find.prev",
        "find.next",
        "app.preferences",
        "file.exit",
        "view.zoom_in",
        "view.zoom_out",
        "view.actual_size",
        "view.fit_page",
        "view.fit_width",
        "tool.snapshot",
        "tool.zoom",
        "view.loupe",
        "view.single_page",
        "view.continuous",
        "view.two_pages",
        "view.two_pages_continuous",
        "view.cover_page",
        "view.right_to_left",
        "view.dark_pages",
        "view.dark_keep_images",
        "view.highlight_fields",
        "view.link_borders",
        "view.rotate_view_cw",
        "view.rotate_view_ccw",
        "view.rotate_view_reset",
        "view.split_horizontal",
        "view.split_vertical",
        "view.remove_split",
        "view.side_pane",
        "view.minimize_ribbon",
        "view.full_screen",
        "view.presentation",
        "nav.next_page",
        "nav.prev_page",
        "nav.first_page",
        "nav.last_page",
        "bookmark.add",
        "bookmark.generate",
        "bookmark.import",
        "bookmark.export",
        "bookmark.copy_text",
        "bookmark.delete_all",
        "nav.back",
        "nav.forward",
        "nav.prev_tab",
        "nav.next_tab",
        "help.about",
        "help.shortcuts",
        "help.updates",
        "help.default_app",
        "help.open_log",
        "help.report",
        "quick.launch",
        "pages.rotate_left",
        "pages.rotate_right",
        "pages.delete",
        "pages.insert",
        "share.email",
        "share.copy_file",
        "share.open_default",
        "share.open_with",
        "share.show_in_folder",
        "pages.replace",
        "pages.duplicate",
        "pages.number",
        "pages.crop",
        "pages.header_footer",
        "pages.watermark",
        "pages.bates",
        "pages.blank",
        "pages.extract",
        "pages.split",
        "pages.merge",
        "convert.merge",
        "form.edit",
        "form.text",
        "form.check",
        "form.radio",
        "form.combo",
        "form.list",
        "form.button",
        "form.props",
        "form.duplicate",
        "form.order",
        "form.align_left",
        "form.align_right",
        "form.align_top",
        "form.align_bottom",
        "form.centre_h",
        "form.centre_v",
        "form.distribute_h",
        "form.distribute_v",
        "form.same_width",
        "form.same_height",
        "form.same_size",
        "form.export",
        "form.import",
        "form.reset",
        "form.flatten",
        "form.highlight_required",
        "review.compare",
    ];
    let now: Vec<_> = COMMANDS.iter().map(|c| c.id).collect();
    assert_eq!(now, IDS);
}

/// Every command is a ribbon button, so none may lack an icon (#139).
#[test]
fn every_command_has_an_icon() {
    for c in COMMANDS {
        assert!(!c.icon.is_empty(), "command {} has no icon", c.id);
    }
}

#[test]
fn rotate_view_commands() {
    let of = |a| COMMANDS.iter().find(|c| c.action == a).unwrap();
    let (cw, ccw, reset) = (
        of(Action::RotateViewCw),
        of(Action::RotateViewCcw),
        of(Action::RotateViewReset),
    );
    let shift_ctrl = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    assert_eq!(cw.shortcut, key(shift_ctrl, Key::Plus));
    assert_eq!(ccw.shortcut, key(shift_ctrl, Key::Minus));
    assert_eq!(reset.shortcut, None);
    // Ctrl+Shift+Plus is also what egui's UI zoom (Ctrl+Plus) takes, which ignores an extra
    // Shift: the commands must be consumed first (`handle_shortcuts`), so the scope is global.
    let zoom = KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus);
    assert!(shift_ctrl.matches_logically(zoom.modifiers));
    assert_eq!(cw.scope, ShortcutScope::Global);
    let doc = CommandState {
        has_document: true,
        ..Default::default()
    };
    assert!((cw.enabled)(&doc) && (ccw.enabled)(&doc));
    assert!(!(reset.enabled)(&doc), "upright: nothing to reset");
    let turned = CommandState {
        view_turned: true,
        ..doc
    };
    assert!((reset.enabled)(&turned));
    // The group follows Page Display in the View tab.
    let groups: Vec<_> = COMMANDS
        .iter()
        .filter(|c| c.tab == Tab::View)
        .map(|c| c.group)
        .collect();
    let after = groups
        .iter()
        .rposition(|g| *g == "group.page_display")
        .unwrap();
    assert_eq!(groups[after + 1], "group.rotate_view");
}

#[test]
fn split_view_commands() {
    let of = |a| COMMANDS.iter().find(|c| c.action == a).unwrap();
    let (h, v, remove) = (
        of(Action::SplitHorizontal),
        of(Action::SplitVertical),
        of(Action::RemoveSplit),
    );
    let doc = CommandState {
        has_document: true,
        ..Default::default()
    };
    assert!((h.enabled)(&doc) && (v.enabled)(&doc));
    assert!(!(remove.enabled)(&doc), "nothing to remove");
    assert!(!(h.checked.unwrap())(&doc) && !(v.checked.unwrap())(&doc));
    let split = CommandState {
        split: Some(SplitDir::Horizontal),
        ..doc
    };
    assert!((remove.enabled)(&split));
    assert!((h.checked.unwrap())(&split) && !(v.checked.unwrap())(&split));
    assert!(!(h.enabled)(&CommandState::default()));
    // The group follows Rotate View in the View tab.
    let groups: Vec<_> = COMMANDS
        .iter()
        .filter(|c| c.tab == Tab::View)
        .map(|c| c.group)
        .collect();
    let after = groups
        .iter()
        .rposition(|g| *g == "group.rotate_view")
        .unwrap();
    assert_eq!(groups[after + 1], "group.split_view");
}

#[test]
fn share_commands_need_a_file() {
    let share: Vec<_> = COMMANDS.iter().filter(|c| c.tab == Tab::Share).collect();
    assert_eq!(share.len(), 5);
    assert!(share.iter().all(|c| c.shortcut.is_none()));
    let none = CommandState::default();
    let file = CommandState {
        has_document: true,
        has_file: true,
        ..Default::default()
    };
    for c in &share {
        assert!(!(c.enabled)(&none), "{} without a file", c.id);
    }
    let email = share.iter().find(|c| c.id == "share.email").unwrap();
    assert!((email.enabled)(&file));
}

/// The states a command can be in that matter for the reasons (#160).
fn reason_states() -> Vec<CommandState> {
    let file = CommandState {
        has_document: true,
        has_file: true,
        ..Default::default()
    };
    vec![
        CommandState::default(),
        // A recovered copy: a document, but no file of its own.
        CommandState {
            has_document: true,
            ..Default::default()
        },
        file,
        CommandState {
            unsaved: true,
            ..file
        },
        CommandState {
            print_denied: true,
            copy_denied: true,
            ..file
        },
    ]
}

#[test]
fn a_disabled_share_command_says_why_and_an_enabled_one_does_not() {
    for s in reason_states() {
        for c in COMMANDS {
            let why = disabled_reason(c, &s);
            if (c.enabled)(&s) {
                assert_eq!(why, None, "{} is enabled but has a reason", c.id);
            } else if c.tab == Tab::Share {
                assert!(why.is_some(), "{} is disabled without a reason", c.id);
            }
            if let Some(key) = why {
                assert_ne!(crate::i18n::tr(key), key, "no text for {key}");
            }
        }
    }
}

#[test]
fn copy_file_is_off_with_unsaved_changes_everywhere() {
    let copy = COMMANDS.iter().find(|c| c.id == "share.copy_file").unwrap();
    let saved = CommandState {
        has_document: true,
        has_file: true,
        ..Default::default()
    };
    let unsaved = CommandState {
        unsaved: true,
        ..saved
    };
    assert_eq!((copy.enabled)(&saved), crate::shellfile::SUPPORTED);
    assert!(!(copy.enabled)(&unsaved));
    if crate::shellfile::SUPPORTED {
        assert_eq!(disabled_reason(copy, &unsaved), Some("tabmenu.save_first"));
        assert_eq!(
            copy_file_why(true, true, true, true),
            Some("tabmenu.save_first")
        );
        assert_eq!(copy_file_why(true, true, true, false), None);
    }
    assert_eq!(
        copy_file_why(false, true, true, false),
        Some("tabmenu.windows_only")
    );
    assert_eq!(
        copy_file_why(true, false, false, false),
        Some("command.no_document")
    );
}

#[test]
fn other_reasons_follow_the_state() {
    let state = |f: fn(&mut CommandState)| {
        let mut s = CommandState {
            has_document: true,
            has_file: true,
            ..Default::default()
        };
        f(&mut s);
        s
    };
    let by_id = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
    // Something that needs a document says so.
    let bookmark = by_id("bookmark.copy_text");
    assert_eq!(
        disabled_reason(bookmark, &CommandState::default()),
        Some("command.no_document")
    );
    // Signatures: a document is needed, and one that has signatures.
    let signatures = by_id("protect.signatures");
    assert_eq!(
        disabled_reason(signatures, &CommandState::default()),
        Some("command.no_document")
    );
    let unsigned = CommandState {
        has_document: true,
        ..CommandState::default()
    };
    assert_eq!(
        disabled_reason(signatures, &unsigned),
        Some("signatures.none")
    );
    assert!((signatures.enabled)(&CommandState {
        has_signatures: true,
        ..unsigned
    }));
    assert!(!(signatures.enabled)(&CommandState {
        has_signatures: true,
        ..CommandState::default()
    }));
    // Enter Owner Password (#172): only for a restricted document, and it says why not.
    let owner = by_id("protect.owner_password");
    assert_eq!(
        disabled_reason(owner, &CommandState::default()),
        Some("command.no_document")
    );
    assert_eq!(disabled_reason(owner, &unsigned), Some("unlock.none"));
    assert!(!(owner.enabled)(&unsigned));
    let restricted = CommandState {
        restricted: true,
        ..unsigned
    };
    assert!((owner.enabled)(&restricted));
    assert_eq!(disabled_reason(owner, &restricted), None);
    assert!(!(owner.enabled)(&CommandState {
        restricted: true,
        ..CommandState::default()
    }));
    // Redaction (#108): a document that may be changed, a selection, marks.
    let text = by_id("protect.redact_text");
    let apply = by_id("protect.redact_apply");
    let area = by_id("protect.redact_area");
    assert!((area.enabled)(&unsigned) && (apply.enabled)(&unsigned));
    assert_eq!(
        disabled_reason(text, &unsigned),
        Some("redact.no_selection")
    );
    let selected = state(|s| s.has_selection = true);
    assert!((text.enabled)(&selected));
    let unmarked = state(|s| s.redactions = Some(false));
    assert_eq!(disabled_reason(apply, &unmarked), Some("redact.none"));
    let denied = state(|s| {
        s.redact_denied = true;
        s.has_selection = true;
        s.redactions = Some(true);
    });
    for c in [area, text, apply] {
        assert_eq!(disabled_reason(c, &denied), Some("redact.err.denied"));
        let none = CommandState::default();
        assert_eq!(disabled_reason(c, &none), Some("command.no_document"));
    }
    // Something that is always there has no reason.
    let exit = by_id("file.exit");
    assert_eq!(disabled_reason(exit, &CommandState::default()), None);
    if cfg!(windows) {
        let print = COMMANDS.iter().find(|c| c.action == Action::Print).unwrap();
        let denied = state(|s| s.print_denied = true);
        assert_eq!(disabled_reason(print, &denied), Some("print.err.denied"));
    }
}

#[test]
fn the_small_groups_are_the_four_of_the_issue() {
    assert!(small_group(Tab::View, "group.zoom"));
    assert!(small_group(Tab::View, "group.navigate"));
    assert!(small_group(Tab::Comment, "group.markup"));
    assert!(small_group(Tab::Comment, "group.shapes"));
    assert!(!small_group(Tab::Comment, "group.zoom"));
    assert!(!small_group(Tab::Share, "group.share"));
    // Every listed group exists in its tab.
    for (tab, group) in SMALL_GROUPS {
        assert!(
            COMMANDS.iter().any(|c| c.tab == *tab && c.group == *group),
            "{group}"
        );
    }
}

#[test]
fn ids_and_shortcuts_are_unique() {
    let mut ids = HashSet::new();
    let mut shortcuts = HashSet::new();
    for c in COMMANDS {
        assert!(ids.insert(c.id), "duplicate command id {}", c.id);
        if let Some(s) = c.shortcut {
            assert!(
                shortcuts.insert((s.modifiers, s.logical_key)),
                "shortcut of {} is used twice",
                c.id
            );
        }
    }
}

/// A shortcut a text field handles itself must be a `Viewer` one (it stays with the focused
/// field), and the check must really see those keys.
#[test]
fn text_field_shortcuts_are_viewer_scoped() {
    for c in COMMANDS {
        if let Some(s) = c.shortcut {
            assert_eq!(
                text_field_uses(&s),
                c.scope == ShortcutScope::Viewer,
                "scope of {} does not match its shortcut",
                c.id
            );
        }
    }
    let k = |m, k| KeyboardShortcut::new(m, k);
    assert!(text_field_uses(&k(Modifiers::NONE, Key::PageUp)));
    assert!(text_field_uses(&k(Modifiers::COMMAND, Key::End)));
    assert!(text_field_uses(&k(Modifiers::COMMAND, Key::A)));
    assert!(!text_field_uses(&k(Modifiers::NONE, Key::F3)));
    assert!(!text_field_uses(&k(Modifiers::COMMAND, Key::F)));
    assert!(!text_field_uses(&k(Modifiers::COMMAND, Key::Tab)));
}

/// Every label, group and tab key exists in every built-in language.
#[test]
fn translation_keys_exist() {
    for (code, map) in crate::i18n::builtin_catalogs() {
        let mut keys: Vec<&str> = Tab::ALL.iter().map(|t| t.label()).collect();
        for c in COMMANDS {
            keys.push(c.label);
            keys.push(c.group);
        }
        for k in keys {
            assert!(map.contains_key(k), "{code}: missing translation key {k}");
        }
    }
}

/// Every command has a description in every built-in language, and no description is left over
/// from a command that is gone (#209).
#[test]
fn every_command_has_a_description() {
    for (code, map) in crate::i18n::builtin_catalogs() {
        for c in COMMANDS {
            let text = map.get(&format!("desc.{}", c.id));
            assert!(
                text.is_some_and(|t| !t.trim().is_empty()),
                "{code}: command {} has no description",
                c.id
            );
        }
        for key in map.keys() {
            if let Some(id) = key.strip_prefix("desc.") {
                assert!(
                    COMMANDS.iter().any(|c| c.id == id),
                    "{code}: {key} has no command"
                );
            }
        }
    }
}

#[test]
fn page_commands_follow_the_position() {
    let state = |page, page_count| CommandState {
        has_document: true,
        page,
        page_count,
        ..CommandState::default()
    };
    let by_id = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
    let (next, prev) = (
        by_id("nav.next_page").enabled,
        by_id("nav.prev_page").enabled,
    );
    assert!(!next(&state(2, 3)) && prev(&state(2, 3)));
    assert!(next(&state(0, 3)) && !prev(&state(0, 3)));
    assert!(
        !next(&CommandState::default()),
        "no document, nothing to do"
    );
    // Two pages: the last spread has no next one, from either of its pages (#112).
    let two = |page, page_count, two_page_cover| CommandState {
        view: ViewMode::TwoPagesContinuous,
        two_page_cover,
        ..state(page, page_count)
    };
    assert!(!next(&two(2, 4, false)) && !next(&two(3, 4, false)));
    assert!(next(&two(1, 4, false)) && !prev(&two(1, 4, false)));
    assert!(next(&two(2, 4, true)) && prev(&two(1, 4, true)));
    let cover = by_id("view.cover_page").enabled;
    assert!(cover(&two(0, 4, false)) && !cover(&state(0, 4)));
    let rtl = by_id("view.right_to_left").enabled;
    assert!(rtl(&two(0, 4, false)) && !rtl(&state(0, 4)));
}

#[test]
fn the_snapshot_tool_follows_the_copy_permission() {
    let snap = COMMANDS.iter().find(|c| c.id == "tool.snapshot").unwrap();
    let open = CommandState {
        has_document: true,
        ..Default::default()
    };
    let denied = CommandState {
        copy_denied: true,
        ..open
    };
    assert!((snap.enabled)(&open));
    assert_eq!(disabled_reason(snap, &open), None);
    assert!(!(snap.enabled)(&denied));
    assert_eq!(disabled_reason(snap, &denied), Some("convert.err.denied"));
    assert!(!(snap.enabled)(&CommandState::default()));
}

/// The Form tab (#123) works on a document that has fields; exporting follows the permission to
/// copy, importing and resetting the one to fill in forms.
#[test]
fn form_commands_need_fields_and_the_right_permissions() {
    let of = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
    let doc = CommandState {
        has_document: true,
        ..Default::default()
    };
    let form = CommandState {
        has_form: true,
        ..doc
    };
    let ids = [
        "form.export",
        "form.import",
        "form.reset",
        "form.flatten",
        "form.highlight_required",
    ];
    for id in ids {
        let c = of(id);
        assert_eq!(c.tab, Tab::Form);
        assert!(!(c.enabled)(&CommandState::default()), "{id}: no document");
        assert!(!(c.enabled)(&doc), "{id}: no fields");
        assert!((c.enabled)(&form), "{id}: fields");
    }
    // Fields without a document are nothing.
    assert!(!(of("form.export").enabled)(&CommandState {
        has_form: true,
        ..Default::default()
    }));
    let no_copy = CommandState {
        copy_denied: true,
        ..form
    };
    assert!(!(of("form.export").enabled)(&no_copy));
    assert!((of("form.import").enabled)(&no_copy));
    let no_fill = CommandState {
        fill_denied: true,
        ..form
    };
    assert!((of("form.export").enabled)(&no_fill));
    assert!(!(of("form.import").enabled)(&no_fill));
    assert!(!(of("form.reset").enabled)(&no_fill));
    assert!((of("form.flatten").enabled)(&no_fill));
    // The reasons.
    let why = |id: &str, s: &CommandState| disabled_reason(of(id), s);
    assert_eq!(
        why("form.export", &CommandState::default()),
        Some("command.no_document")
    );
    assert_eq!(why("form.reset", &doc), Some("form.none"));
    assert_eq!(why("form.export", &no_copy), Some("convert.err.denied"));
    assert_eq!(why("form.import", &no_fill), Some("form.error.fill_denied"));
    assert_eq!(why("form.flatten", &form), None);
    // The toggle shows its state.
    let on = CommandState {
        highlight_required: true,
        ..form
    };
    let toggle = of("form.highlight_required").checked.unwrap();
    assert!(toggle(&on) && !toggle(&form));
}

/// The commands of Edit Form (#122): they need a document that may be changed; the properties also
/// a selected field; the tool of the mode shows as checked.
#[test]
fn edit_form_commands() {
    let by_id = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
    let none = CommandState::default();
    let doc = CommandState {
        has_document: true,
        ..Default::default()
    };
    let denied = CommandState {
        has_document: true,
        design_denied: true,
        ..Default::default()
    };
    for id in [
        "form.edit",
        "form.text",
        "form.check",
        "form.radio",
        "form.combo",
        "form.list",
        "form.button",
    ] {
        let c = by_id(id);
        assert!(!(c.enabled)(&none), "{id} needs a document");
        assert!((c.enabled)(&doc), "{id} works in a document without a form");
        assert!(
            !(c.enabled)(&denied),
            "{id} must not work where changes are refused"
        );
        assert_eq!(disabled_reason(c, &none), Some("command.no_document"));
        assert_eq!(disabled_reason(c, &denied), Some("field.err.denied"));
    }
    let props = by_id("form.props");
    assert!(!(props.enabled)(&doc));
    assert_eq!(disabled_reason(props, &doc), Some("field.none_selected"));
    let picked = CommandState {
        form_selected: true,
        ..doc
    };
    assert!((props.enabled)(&picked));
    // The mode is checked while one of its tools is on, the tool of the kind only for its own.
    let on = CommandState {
        form_tool: Some("form_check"),
        ..doc
    };
    assert!(by_id("form.edit").checked.is_some_and(|f| f(&on)));
    assert!(by_id("form.check").checked.is_some_and(|f| f(&on)));
    assert!(!by_id("form.text").checked.is_some_and(|f| f(&on)));
    assert!(!by_id("form.edit").checked.is_some_and(|f| f(&doc)));
}

/// A signed version (#173): what changes or saves the document is off and says why, the rest works.
#[test]
fn a_read_only_document_keeps_the_commands_that_do_not_change_it() {
    let writable = CommandState {
        has_document: true,
        has_file: true,
        can_save: true,
        can_undo: true,
        can_paste: true,
        can_delete: true,
        pages_allowed: true,
        has_form: true,
        has_selection: true,
        ..CommandState::default()
    };
    let state = CommandState {
        read_only: true,
        ..writable
    };
    for c in COMMANDS {
        let (was, is) = (c.is_enabled(&writable), c.is_enabled(&state));
        assert_eq!(is, was && !c.action.changes_document(), "{}", c.id);
        if was && !is {
            assert_eq!(disabled_reason(c, &state), Some("signed.read_only"));
        }
    }
    let on = |id: &str| COMMANDS.iter().find(|c| c.id == id).unwrap();
    assert!(on("file.save").is_enabled(&writable) && !on("file.save").is_enabled(&state));
    assert!(on("file.save_as").is_enabled(&state));
}
