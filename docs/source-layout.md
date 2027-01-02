# Source layout

The files of `src/` and the conventions of the code.

[← Back to README](../README.md)

| File | Purpose |
|------|---------|
| `src/main.rs` | window start-up, renderer choice (OpenGL, wgpu fallback with DX12 preference) |
| `src/app/mod.rs` | the `App` struct, helper types / consts, `App::new`, the frame loop (`eframe::App::ui`) |
| `src/app/frame.rs`, `src/app/window_state.rs` | the parts of one frame in their order (program, main window, tool windows); `WindowState`: what belongs to one main window, the active tab as a `TabKey` (#130) |
| `src/app/windows.rs`, `src/app/monitor.rs` | several main windows: which one is the current one, drawing them, moving a tab, closing (#130); the work area of the monitor for the place of a new one |
| `src/app/second_view.rs`, `src/app/tabs/drag.rs`, `src/app/tabs/drag_native.rs`, `src/app/placing.rs`, `src/app/windows/session.rs`, `src/app/windows/first.rs` (tests: `windows_app_tests.rs`, `windows_dialog_tests.rs`, `windows_close_tests.rs`, `windows_session_tests.rs`, `second_view_tests.rs`, `view_loss_tests.rs`, `tabs/drag_app_tests.rs`) | several main windows (#130): one document in two windows; dragging tabs out and in; where a window goes; the windows of the last session, the place of the first one |
| `src/app/native_window.rs`, `src/app/window_access.rs` (Windows), `src/app/dialogs/preferences.rs` | tool windows (OS window or inside the main window); their controls for screen readers (#144); the Preferences window |
| `src/app/dialogs/` | one file per window (`about.rs`) |
| `src/pdf/` | PDF engine: `mod.rs` (`PdfBackend` trait, types), `backend.rs` (the backend of the program: files, passwords, edit sessions), `engine.rs` (`RawEngine`, what only PDFium can do), `pdfium.rs` (`LocalEngine`: loading the library and the one `impl RawEngine` block, kept whole although it is over 800 lines), `composite.rs` (base + update read as one file), `pdfium_read.rs` (outline, links and text of a page); tests: `pdfium_tests.rs` (open, render, security, outline, text and the shared helpers), `pdfium_print_tests.rs`, `pdfium_reopen_tests.rs` (caches, reopening, labels, moved file), `pdfium_dark_tests.rs`; `service.rs` (worker threads, jobs), `router.rs` (which worker gets a job), `mock.rs` (tests) |
| `src/pdf/annot.rs` (tests: `annot_tests.rs`) | text annotations: their data, view <-> PDF user space (page box, rotation), line breaks (pure, tested) |
| `src/pdf/appearance.rs` (tests: `appearance_tests.rs`) | the embedded font subset and the appearance stream of a text annotation (`lopdf` objects) |
| `src/pdf/edit.rs`, `edit/types.rs`, `edit/pagestate.rs`, `edit/tail.rs`, `edit/base.rs`, `edit/slim.rs`, `edit/scan.rs`, `edit/write.rs`, `edit_parse.rs` (tests: `edit_tests.rs` with the shared helpers, its children `edit_comments_tests.rs`, `edit_turned_tests.rs`; `edit_base_tests.rs`) | the edit session: comment annotations of a file, changes written as one incremental update (`lopdf`). `edit.rs` holds the session and `apply` / `revert`, `types.rs` the data types, errors and file functions (re-exported from `edit`), `pagestate.rs` the pages as shown and the page operations, `tail.rs` the building of the update, `base.rs` the bytes of the file (in memory or on disk), `slim.rs` drops the stream data of the parsed file (#64) |
| `src/pdf/form.rs`, `form_ap.rs`, `edit/fields.rs` (tests: `edit_form_tests.rs`) | form fields (#15): reading the field tree, the appearance stream of a value, writing `/V` / `/AS` / `/AP` into the update |
| `src/pdf/form_script.rs`, `form_format.rs`, `form_sources.rs`, `src/editing/form_calc.rs` (tests: `*_tests.rs`, `edit_formscript_tests.rs`) | the Acrobat scripts of fields that are carried out without a script engine (#78): recognising them, formats of numbers and dates, what a calculation reads, the calculation |
| `src/editing/fields.rs`, `src/app/forms.rs` (tests: `forms_tests.rs`) | what a click or typing does with a field (`FieldOp`, grouped widgets, draft); the fields on the page (egui) |
| `src/pdf/markup.rs` (tests: `markup_tests.rs`, a child of `edit_tests.rs`; its children include `edit_shapes_tests.rs`, `edit_textrect_tests.rs`) | appearance streams and geometry of highlights, underlines, strikeouts and notes |
| `src/pdf/remote/` | PDFium in helper processes (#27): `mod.rs` (`RemoteEngine`, `Watch`), `client.rs` (one process), `server.rs` (the helper), `wire.rs` / `bytes.rs` (messages), `tests.rs` |
| `src/pdf/protocol.rs`, `src/pdf/backend_edit.rs` (tests: `pdfium_edit_tests.rs`, `pdfium_unlock_tests.rs`) | requests / answers of the PDF worker; showing an edited document (base + update) |
| `src/pagelabels.rs` | page labels in the UI: name of a page, which page a typed label means (pure, tested) |
| `src/pdf/dark.rs` | night reading: lightness inversion of a rendered tile with a contrast floor, putting the kept pictures back (pure, tested) |
| `src/pdf/pictures.rs` | the pictures of a page (also inside Form XObjects), what is done with each in the dark, their cache |
| `src/pdf/picture_kind.rs` | photo or line art, the white background of a picture (pure, tested) |
| `src/pdf/picture_parts.rs` | the text parts of a scan that is one picture with a photo (#182; pure, tested) |
| `src/pdf/picture_render.rs` | drawing pictures alone: the other objects of the page are switched off meanwhile |
| `src/tilecache.rs` | LRU cache with a byte budget for the rendered tiles |
| `src/app/document.rs`, `src/app/opening.rs`, `src/app/viewmode.rs` | `DocView` / `DocTab`, path keys; opening files and the worker's answers; zoom / view-mode accessors, dark pages, page navigation (#159) |
| `src/app/viewstate.rs`, `src/app/viewer.rs`, `src/app/viewport.rs`, `src/splitview.rs` | the per-view state (scroll, zoom, current page, Back / Forward); the central panel coordinating one or two views; one scrolling page view (`show_view`, `merge_frames`); pure split rules (#114) |
| `src/app/ribbon.rs`, `src/app/statusbar.rs` | the ribbon (from the command registry), the status bar |
| `src/shortcuts.rs`, `src/app/dialogs/shortcuts.rs`, `src/app/quickaccess.rs` | custom keyboard shortcuts (#117): the effective table and conflict check (pure), the Keyboard Shortcuts window, the quick access toolbar |
| `src/quicksearch.rs`, `src/app/quicklaunch.rs`, `src/app/quicklaunch_tests.rs` | Quick Launch (#209): the search that ignores case and diacritics and keeps the positions for the highlight (pure, tested); the box in the quick access toolbar, its list and keys |
| `src/view.rs`, `src/view_tests.rs` | zoom, view modes, spreads, page layout, visible tiles (pure, tested; #3, #112) |
| `src/tools/snapshot.rs`, `src/tools/zoom.rs`, `src/app/loupe.rs` | Snapshot and Zoom tools, the loupe window (#115) |
| `src/openedcopy.rs`, `src/app/attach.rs` | attached files (#100): the dialogs and threads; the copies opened with their program and the removal of old unchanged ones (#249) |
| `src/mail.rs`, `src/app/share.rs` | the Share tab (#118): MAPI / `xdg-email`, temporary copies, the commands |
| `src/pageview.rs`, `src/app/rotateview.rs` | Rotate View (#113): `Turn`, the page↔screen transform; turn state, typing only upright, turned textures |
| `src/presentation.rs`, `src/power.rs`, `src/app/fullscreen.rs` | full screen and presentation (#116): keys, timers, `SetThreadExecutionState` guard, hidden chrome and the thin toolbar |
| `src/icons.rs`, `assets/icons/` | embedded Tabler SVG icons tinted by the theme |
| `src/app/tabs/` | tabs: `mod.rs` activating, closing, switching, labels and the title style; `strip.rs` the tab strip, the sorted tab list, moving and dragging; `remember.rs` the recent files list, session sync / restore |
| `src/app/page_preview.rs`, `src/app/dialogs/delete_pages.rs` | the preview of pages in a window (#252) and the Delete Pages window |
| `src/app/splitbutton.rs` | the arrow and the menu of a split button (Save, #256), a registry command as a menu entry |
| `src/previews.rs` | low-resolution previews of the pages around the view (order, cache, one request at a time) |
| `src/update.rs` (tests: `update_tests.rs`), `src/http.rs` (tests: `http_tests.rs`), `src/app/dialogs/update.rs` | update check over WinHTTP, download, in-place installation of exe + `pdfium.dll`, restart; the Updates window |
| `src/recent.rs` | labels of the Recent Files list, background check for missing files |
| `src/app/uizoom.rs`, `src/app/zoomparts.rs` | zoom of the interface, the left pane and the windows (#176): the portable mechanism, its use in `App` |
| `src/places.rs`, `src/app/placesync.rs`, `src/reading.rs` | remembered positions and zoom of every document (#175): the store `places.json` with its writer thread, its use in `App`, the places reached by reading (pure) |
| `src/session.rs`, `src/instance.rs` | `session.json` (open tabs, crash flag); single instance (loopback TCP + token) |
| `src/cli.rs`, `src/cliprint.rs`, `src/console.rs`, `src/fileassoc.rs`, `src/app/dialogs/assoc.rs` | command line parser (tested), silent `--print`, console output, `.pdf` file association (registry) and its window |
| `src/modal.rs` | the system's file and message dialogs: the only place that shows them (#151) |
| `src/keylayout.rs` | Ctrl+Shift+Plus / Minus with the main-row `+` / `-` keys of layouts without Shift (#162): the layout query (Win32) and the pure event rewrite |
| `src/elevation.rs` | is the program running as administrator (warning in the status bar) |
| `src/commands/` | command registry (ribbon, shortcuts): `mod.rs` the types, `CommandState` and the join of the parts into `COMMANDS` (the order of the commands is behaviour: shortcuts are consumed in it, the first one wins a collision); the commands in contiguous parts in the old order (`file.rs`, `comment.rs`, `select_find.rs`, `display.rs`, `bookmarks_help.rs`, `organize_share.rs`; the tabs are interleaved, do not regroup them); `predicates.rs` the `enabled` / `checked` predicates and `disabled_reason`; `tests.rs` with the golden order of the ids |
| `src/tools.rs`, `src/app/canvas.rs` | the `Tool` trait, its context types and the tool list (`all`, `find`); `tools/hand.rs`, `tools/select_text.rs`, `tools/typewriter.rs` the Hand, Select Text and Typewriter / Callout tools (re-exported from `tools`); `tools/comments.rs` the markup tools (Highlight, Underline, Strikeout), Sticky Note and the menu of a comment on the page; pointer events in page coordinates, menu and overlay of the active tool |
| `src/app/findbar.rs`, `src/app/findall.rs`, `src/app/folderfind.rs`, `src/folderscan.rs`, `src/app/dialogs/find_results.rs` | the find bar, Find in all open documents (queue of documents), Find in a folder (walk + one file at a time), the pure folder walk, the results window |
| `src/pdf/shape.rs`, `src/pdf/shape_ap.rs`, `src/editing/shapes.rs`, `src/tools/shapes.rs`, `src/app/shapebar.rs` | shapes (#97) and free-hand drawing (#98): their data and geometry (pure, tested), writing and reading them, drawing and dragging on the page, the tools and the eraser, the style bar |
| `pdf/picture.rs`, `pdf/stamp.rs`, `pdf/stamp_ap.rs`, `tools/stamps.rs`, `editing/stamps.rs`, `app/stamps.rs` | stamps and images (#99): encoding pictures, the data and geometry, the appearance, the tool, dragging, the window and the clipboard |
| `editing/clipboard.rs`, `app/clipboard.rs` | cut, copy, paste and duplicate of comments (#101) |
| `pdf/bounded_load.rs` | reads a file with lopdf, within limits for its object streams (#240), its objects and its cross-reference rows |
| `pdf/stream_filters.rs` | the filters of a stream in every form, unpacking within a limit, streams that move to another file or protection |
| `pdf/callout.rs`, `pdf/attach.rs`, `app/attach.rs` | callouts and files attached to a page (#100) |
| `panes/comment_filter.rs`, `pdf/xfdf.rs`, `pdf/xfdf_data.rs`, `pdf/stamp_form.rs`, `pdf/edit/xfdf_import.rs`, `pdf/edit/flatten_comments.rs`, `app/comment_files.rs` | filter and sort of the comments, XFDF and the summary, the data of stamps and files (#135), import into the session, the flattened copy (#102) |
| `src/pdf/text.rs` (tests: `text_tests.rs`), `src/app/search.rs` | page text with boxes and the pure find / selection helpers; painting of selection and hits, the search state |
| `src/pdf/regex_scan.rs` (tests: `regex_scan_tests.rs`) | regular expressions of Find (#49, #55): the engine of `regex` in front and a PikeVM over the NFA of `regex-automata` with the rules of a hit (whole words, not spaces only) inside the matching (pure, tested) |
| `src/pdf/links.rs`, `src/app/links.rs` | links of a page (#93): targets, the pure rules (link under a point, allowed web addresses, file of a link, Back / Forward history); the UI cache, following a link, Previous / Next View |
| `src/pdf/edit/outline.rs`, `outline_io.rs`, `outline_session.rs`, `src/panes/bookmarks_edit.rs`, `src/app/bookmarks.rs` | the outline in the edit session (#94): the pure tree and its operations, reading / writing it with lopdf, the session methods; the editing part of the Bookmarks pane (paths, menu, rename); turning the pane's requests into trees for the session |
| `src/outline_text.rs`, `src/app/dialogs/bookmarks_import.rs` | bookmarks as text (#95): the pure `Title<TAB>page` format (export, tolerant parse with reported lines); the Import window |
| `src/pdf/styles.rs`, `src/pdf/pdfium_styles.rs`, `src/outline_gen.rs`, `src/app/dialogs/bookmarks_gen.rs` | generating bookmarks (#85): the styled lines of a page (pure grouping, PDFium reading), the pure heading / contents / page generator, the review window |
| `src/pdf/edit/links.rs`, `src/editing/links.rs`, `src/tools/links.rs`, `src/app/dialogs/link_props.rs`, `src/app/link_urls.rs` | making and changing links (#96): reading / writing them in the session, the editing side, the Link tool, the target window, linking the web addresses of the text |
| `src/app/dialogs/replace.rs`, `src/app/page_copy.rs` | Replace Pages and Duplicate Pages (#103): the window; taking pages out of the document as shown on a thread |
| `src/pdf/edit/duplicate.rs` (tests: `edit_duplicate_tests.rs`, `edit_duplicate_saved_tests.rs`) | Duplicate Pages inside the session, sharing the content (#143) |
| `src/portable.rs`, `src/settings_file.rs`, `src/app/dialogs/settings_io.rs` | the portable copy; export and import of the settings (#127) |
| `src/editing/snap.rs` | the points the measuring tools snap to (#200) |
| `src/app/dialogs/number_pages.rs`, `src/pdf/edit/labels.rs` | Number Pages (#107): the window of the label ranges; the ranges, their relabelling for a new page order and the preview text |
| `src/pdf/edit/split.rs`, `merge.rs`, `merge_form.rs`, `merge_layers.rs`, `merge_files.rs`, `merge_tags.rs`, `merge_tags_join.rs` (tests: `edit_split_tests.rs`, `edit_merge_tests.rs`, `edit_merge_carry_tests.rs`, `edit_merge_tags_tests.rs`), `src/splitmerge.rs`, `src/app/dialogs/split.rs`, `merge.rs` | Split Document and Merge Files (#105): the plan and the parts, the new file (pure); the files, progress and messages; the two windows |
| `src/app/selection.rs` | Select All / Select Page, copying and marking the selection (page by page when its text is not cached) |
| `src/panes/`, `src/app/sidepane.rs` | `SidePane` trait and `PaneState` (`mod.rs`), the Thumbnails, Bookmarks and Comments panes (pure layout / row functions + thin UI); the side area (pane strip, requests, F4) |
| `src/recovery.rs`, `src/app/recover.rs`, `src/app/dialogs/recovery.rs`, `src/endsession.rs` | recovery copies of unsaved changes (#62): the record file (pure, tested), the delayed writing and the offer at start, the window, the Windows end-of-session hook |
| `src/undo.rs` | undo / redo stack with a byte budget |
| `src/editing.rs`, `editing/history.rs` (undo / redo and the worker's answers), `editing/textbox.rs`, `editing/comments.rs`, `editing/waiting.rs` (what waits for the session or an answer, #244) (tests: `editing_tests.rs`, its children `editing_tests_comments.rs`, `editing_tests_pages.rs`) | the changes of a document: annotations, saved state, undo, outbox; selecting, dragging and typing text boxes; what the Comments pane does (pick, comment draft, delete with replies, colour, actions waiting for the session) (pure, tested) |
| `src/fonts.rs` | installed fonts usable in a PDF; the copy of a font egui can draw |
| `src/app/edits.rs` | changes in the program: reading the file on first use, sending them to the worker, the answers, undo |
| `src/app/typewriter.rs`, `texteditor.rs`, `typebar.rs` | typewriter in the program: fonts and style; the editor on the page; the style bar, and the colour bar of the markup and Sticky Note tools |
| `src/winclip.rs`, `src/shellfile.rs` | the Windows clipboard written in one transaction (several formats: a file for Explorer, the picture and text of a snapshot; DIB and UTF-16 bytes are pure, tested), files and the shell (Recycle Bin, Open With) |
| `src/save.rs` | writing a file safely: temporary file, stamp check, replace (tested) |
| `src/app/saving/`, `dialogs/unsaved.rs` | Save, Save As (`mod.rs`: the job types, saving, the answers), `copies.rs` (cleaned copy, extracted pages, duplicate tab, mail copy, Split Document), `closing.rs` (closing tabs and the window, waiting for the saves); the question before unsaved changes are closed |
| `src/ocr.rs`, `src/ocr_windows.rs`, `src/pdf/edit/ocrlayer.rs`, `src/app/dialogs/ocr.rs` | OCR (#20): `OcrEngine` trait + result types (pure), the Windows.Media.Ocr engine, the invisible text layer, the OCR window |
| `src/enhance.rs`, `src/app/dialogs/enhance.rs` | enhance scans (#18): crop dark edges, deskew, levels / brightness / contrast, despeckle, black and white (pure, tested); the window that draws the pages, enhances them on a thread and replaces the pages |
| `src/pdf/marks.rs`, `src/pdf/edit/marks.rs` (tests: `edit_marks_tests.rs`), `src/markset.rs`, `src/app/dialogs/marks.rs` | header & footer, watermark, Bates numbering (#106): what a mark is and how it is drawn (pure); writing and removing them in the edit session; window settings and presets (pure); the window |
| `src/cropbox.rs`, `src/pdf/edit/crop.rs` (tests: `edit_crop_tests.rs`), `src/tools/crop.rs`, `src/app/dialogs/crop.rs` | Crop Pages (#104): margins, units and finding white margins (pure, tested); the crop box in the edit session; the drag tool; the window and the shading on the pages |
| `src/fillform.rs` (tests: `fillform_tests.rs`) | `--convert fillform` (#197): a filled copy of a form per row of a CSV file, names from a template, checks before the first write |
| `src/export.rs`, `src/cliconvert.rs`, `src/app/dialogs/export.rs` | pages as pictures (#21): strips, PNG / JPEG encoders (pure, tested); `--convert`; the Export Images window |
| `src/pdf/edit/security.rs` (tests: `edit_security_tests.rs`), `src/app/dialogs/security.rs` | change / remove the passwords and permissions (#19): AES-256 state with a random key, owner check; the Security Properties window; `src/app/dialogs/unlock.rs`: the owner password of an open document (#172) |
| `src/pdf/signature.rs`, `src/pdf/signature_diff.rs`, `src/sigverify.rs`, `src/sigverify_win.rs`, `src/sigattrs.rs`, `src/der.rs`, `src/crypt32.rs` (tests: `*_tests.rs`), `src/app/dialogs/signatures.rs` | digital signatures (#109): parsing, what was added after signing, the state rules (pure), CryptoAPI, the signed attributes (#173, pure) and a strict DER reader; the declarations of `crypt32` shared with signing; the Signatures window |
| `src/pdf/signature_diff/source.rs`, `decrypted.rs`, `value.rs` (tests: `names_tests.rs`, `spelling_tests.rs` there) | #230: how the names of fields and locks are written in an encrypted file; whether the texts were decrypted; whether two values of a field are different ones for a person |
| `src/pdf/signature_diff/misread.rs`, `src/pdf/signature_diff/lost.rs`, `src/pdf/signature_diff/taken.rs` (tests: `misread_tests.rs`, `misread_review_tests.rs`, `taken_tests.rs` there) | #234, #235, #236: files that may hide a lock because lopdf and PDFium read them differently |
| `src/siglost.rs`, `src/app/lost_signatures.rs` | #230: the search for lost signatures after a document was opened |
| `src/pdf/signature_raw.rs` (tests: also `src/sigverify_lost_tests.rs`), `src/pdf/signature_diff/structure.rs`, `src/pdf/signature_diff/work.rs`, `src/pdf/signature_diff/held.rs` (tests: `relaxed_tests.rs`, `entry_tests.rs`, `review_tests.rs`, `review2_tests.rs`, `review3_tests.rs`, `work_tests.rs` there) | #215: signatures found by the bytes alone when the document lists none; the structure element of a new comment; how much work a verification may be; which signed objects were held against another one |
| `src/pdf/measure.rs`, `src/pdf/shape_measure.rs`, `src/editing/measure.rs`, `src/tools/measure.rs`, `src/app/dialogs/calibrate.rs` | measuring (#125): scale, `/Measure` and `/VP`; the caption; which scale applies and placing; the tools; the Calibrate window |
| `src/timestamp.rs`, `src/timestamp_win.rs`, `src/cms_win.rs`, `src/sigchain.rs` (tests: `timestamp_tests.rs`, `timestamp_win_tests.rs`, `cms_tests.rs`) | time stamps (#173): the structures of RFC 3161 (pure), checking a token; signed messages of CryptoAPI, shared with signatures; what the certificate chain means (pure) |
| `src/stamping_win.rs`, `src/app/dialogs/sign_stamp.rs` (tests: `stamping_win_tests.rs`, `signing_stamp_tests.rs`) | adding a time stamp when signing (#173): the request to the server, the token put into the message; the texts of the window |
| `src/pdf/edit/sigfield.rs`, `src/editing/signature.rs` (tests: `pdf/edit_sigfield_tests.rs`) | removing an empty signature field (#187) |
| `src/pdf/edit/sign.rs` (tests: `pdf/edit_sign_tests.rs`) | signing (#110), the pure core: the update with the signature, the placeholders, the sealing |
| `src/pdf/edit/sign_rights.rs`, `sign_source.rs`, `src/pdf/signature_diff/encryption.rs` (tests: `pdf/edit_sign_encrypted_tests.rs`, `edit_sign_encrypted_review_tests.rs`) | signing encrypted documents (#186): the password, the encryptions that are understood, what the permissions allow; that everything written again was decrypted; a later change of the encryption |
| `src/pdf/edit/sign_look.rs`, `src/sign_win.rs` (tests: `sign_win_tests.rs`), `src/signing.rs`, `src/tools/sign.rs`, `src/app/dialogs/sign.rs` + `sign_form.rs` | signing (#110): the look of a visible signature, the signer of Windows, the flow (read, sign, check, write), Place Signature, the window |
| `src/pdf/edit/hidden/` (tests: `pdf/edit_hidden*_tests.rs`) | The content of switched-off layers and invisible text for Sanitize Document (#184, pure): which layers are hidden, the walk through all that is drawn and the new content streams, what is still in use, the list of layers |
| `src/pdf/edit/sanitize.rs`, `src/app/dialogs/sanitize.rs` (tests: `pdf/edit_sanitize_tests.rs`) | Sanitize Document (#111): what a file holds of each item and the copy without the chosen ones (pure); the window |
| `src/pdf/field_design.rs`, `field_order.rs`, `edit/design.rs`, `edit/taborder.rs` (tests: `edit_design_tests.rs`, `edit_design_review_tests.rs`, `edit_taborder_tests.rs`, `edit_formgesture_tests.rs`) | creating and changing form fields (#122): the properties as keys of a file, the order; the rules and writing the form |
| `src/editing/form_design.rs` + `form_design/`, `src/editing/field_props.rs`, `src/tools/form_design.rs`, `src/app/form_design.rs`, `src/app/dialogs/field_props.rs` | Edit Form mode (#122): selection, gestures, arranging, copies, tab order; the properties window |
| `src/textflow_tables.rs`, `textflow_tables_aligned.rs`, `textflow_tables_page.rs`, `textflow_tables_hrules.rs`, `textflow_tables_multiline.rs`, `textflow_tables_join.rs`, `textflow_write_tables.rs`, `src/pdf/pdfium_rules.rs` (tests: `textflow_tables_tests.rs`, `textflow_tables_more_tests.rs`, `pdf/edit_textflow_tables_tests.rs`) | Export to Word, tables (#195, #204): ruled and aligned tables; writers; the rules of a page on the worker |
| `src/summary_pdf.rs`, `src/app/saving/summary.rs` | Print Summary (#136): the comments as pages; making and opening them |
| `src/pdf/formdata.rs`, `formdata_xfdf.rs`, `formdata_fdf.rs`, `formdata_csv.rs`, `src/editing/form_fill.rs`, `src/app/form_files.rs`, `src/commands/form.rs` | form data (#123): the model and its three formats, import / reset / clear as one step, the commands of the Form tab; new appearances before flattening: `src/pdf/edit/refresh_looks.rs` (#198) |
| `src/compare_visual.rs`, `compare_visual_pages.rs`, `_align.rs`, `_diff.rs`, `_tiles.rs`, `_model.rs`, `_synth.rs` (test pages), `src/app/dialogs/compare/running.rs` | Compare Documents, visual mode (#201): the driver, which page is which, one page laid over the other, the differences, other letters in the same place, places and marks; the thread of both modes |
| `src/compare.rs`, `compare_diff.rs`, `compare_report.rs`, `compare_comments.rs`, `src/app/dialogs/compare.rs`, `compare/writing.rs`, `src/app/saving/marked.rs` (tests: `compare_tests.rs`, `compare_diff_tests.rs`, `compare_comments_tests.rs`) | Compare Documents (#124): words and changes; the sequence diff; the report; the differences as comments (#202); window, thread and overlay; the buttons that write; the marked copy |
| `src/textflow_pictures.rs`, `textflow_write_pictures.rs`, `src/pdf/pdfium_pictures.rs` (tests: `*_tests.rs`, `pdf/edit_textflow_pictures_tests.rs`) | Export to Word, pictures (#193): which ones, encoding, place; writers; drawing them on the worker |
| `src/textflow.rs`, `textflow_order.rs`, `textflow_edges.rs`, `textflow_runs.rs`, `textflow_write.rs`, `src/pdf/textstyle.rs`, `src/app/dialogs/word.rs` (tests: `textflow_tests.rs`, `textflow_write_tests.rs`, `pdf/edit_textflow_tests.rs`) | Export to Word (#121): lines → paragraphs / headings / lists / columns; HTML, RTF and DOCX writers (ZIP by hand) |
| `src/pdf/edit/optimise.rs`, `optimise_images.rs`, `src/app/dialogs/optimise.rs` (tests: `pdf/edit_optimise_tests.rs`) | Optimise (#120): a smaller copy of a document and where its space goes |
| `src/pdf/edit/redact/`, `src/pdf/edit/redact_marks.rs`, `src/pdf/redactmark.rs`, `src/redaction.rs`, `src/redaction/`, `src/pdf/inmemory.rs`, `src/editing/redact.rs`, `src/tools/redact.rs`, `src/app/redact.rs`, `src/app/dialogs/redact_search.rs`, `redact_apply.rs` (tests: `pdf/edit_redact*_tests.rs`, `redaction/tests.rs`) | Redaction (#108): the core that removes (pure); the marks of a written file (pure); a mark, its look and the areas of a text (pure); from the marks to the checked file, engine behind the `Eyes` trait; files in memory on the PDF worker, asked by a thread that waits; drawing and removing marks; the Mark Area tool; the commands; the two windows |
| `src/imagepdf.rs`, `src/imagepdf_read.rs`, `src/imagepdf_tiff.rs` (tests: `imagepdf_tests.rs`, `pdf/pdfium_imagepdf_tests.rs`), `src/app/dialogs/create_pdf.rs` | Create PDF from pictures (#119): placement and the file, reading pictures, TIFF; the window |
| `src/diag/`, `src/app/dialogs/report.rs` | the log file (#126): `mod.rs` the logger and the panic hook, `scrub.rs` taking out paths and names, `report.rs` the text of the report, `sys.rs` versions; the Report a Problem window |
| `src/app/markup.rs` | comments on the page: keys of the picked comment, Edit comment from its menu, showing the Comments pane for a comment to write |
| `src/app/engine.rs` | running commands, shortcuts, the command state |
| `src/print.rs`, `src/print/devmode.rs`, `src/pdf/winprint.rs`, `src/app/printing.rs`, `src/app/dialogs/print.rs`, `src/app/dialogs/print/device.rs`, `src/app/dialogs/print/preview.rs` | printing: pure page range / copies / placement on the paper and the duplex and color fields of a `DEVMODE` (tested); Win32 printer list, device context and print session; the job state and progress; the Print window with its duplex and color controls and its preview |
| `vendor/lopdf/` | patched copy of `lopdf` 0.48.0: a limit for the values of object streams (#240); a new version needs the patch again (see its `PATCHES.md`) |
| `vendor/pdfium-render/` | patched copy of `pdfium-render` 0.9.7 (see its `PATCHES.md`) |
| `src/config.rs` | `Config` (serde defaults), load / atomic save |
| `src/i18n.rs` | `t!()` macro, language files, built-in languages, completeness test |
| `src/icon.rs` | the icon drawn in code (window icon, `.ico` for `build.rs`) |
| `src/app/scrolltrack.rs` | a press beside the handle of the scroll bar moves by a page |
| `src/cursors.rs` | mouse pointers drawn in code (open / closed hand, cross with an I-beam, the zoom magnifiers) and the one end-of-frame call that applies them |
| `build.rs` | embeds the icon and version information into the exe (Windows) |
| `lang/*.lang` | built-in translations (en, sk) |

## Conventions

- `src/app/` is split by area (one `impl App` block per file). Each submodule starts with
  `use crate::app::*;`, which gives it the imports, private types and consts of `mod.rs`.
  Methods used outside their own file are `pub(in crate::app) fn`; shared free helpers are
  `pub(in crate::app)` and glob-imported in `mod.rs` (`use table::*;`). Keep files under ~800 lines.
- A new window → `src/app/dialogs/<name>.rs` and `mod <name>;` in `dialogs/mod.rs`.
- Pure logic goes into its own module with unit tests; UI code stays thin.
- Every user-visible string goes through `t!("key")`, and the key goes into both `lang/*.lang` (en, sk).
- Heavy work runs off the UI thread (a worker thread + a channel polled in the frame loop).
- New settings are fields of `Config` with a default.
- Code is `rustfmt`-clean and `clippy -D warnings`-clean; `#[allow(dead_code)]` only with a reason.
