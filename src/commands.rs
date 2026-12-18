//! The command registry: **one list** every part of the UI is built from.
//!
//! A command is declared once in [`COMMANDS`]; the ribbon, the keyboard shortcuts and the
//! shortcuts window are generated from it, so a new feature registers its command
//! here and appears everywhere. Handlers are not stored in the table: a command names an
//! [`Action`] and `App::run_action` executes it (keeps this module free of the UI state and the
//! table a plain `const`).

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

use crate::pdf::shape::ShapeKind;
use crate::splitview::SplitDir;
use crate::view::{self, ViewMode};

/// The ribbon tabs (modelled on PDF-XChange Editor), in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Home,
    View,
    Comment,
    Protect,
    Form,
    Organize,
    Convert,
    Share,
    Review,
    Accessibility,
    Bookmarks,
    Help,
}

impl Tab {
    pub const ALL: [Tab; 12] = [
        Tab::Home,
        Tab::View,
        Tab::Comment,
        Tab::Protect,
        Tab::Form,
        Tab::Organize,
        Tab::Convert,
        Tab::Share,
        Tab::Review,
        Tab::Accessibility,
        Tab::Bookmarks,
        Tab::Help,
    ];

    /// The stable id kept in the settings.
    pub fn id(self) -> &'static str {
        match self {
            Tab::Home => "home",
            Tab::View => "view",
            Tab::Comment => "comment",
            Tab::Protect => "protect",
            Tab::Form => "form",
            Tab::Organize => "organize",
            Tab::Convert => "convert",
            Tab::Share => "share",
            Tab::Review => "review",
            Tab::Accessibility => "accessibility",
            Tab::Bookmarks => "bookmarks",
            Tab::Help => "help",
        }
    }

    /// The tab with this id (Home for an unknown one).
    pub fn from_id(id: &str) -> Tab {
        Tab::ALL
            .into_iter()
            .find(|t| t.id() == id)
            .unwrap_or(Tab::Home)
    }

    /// The translation key of the tab title.
    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => "tab.home",
            Tab::View => "tab.view",
            Tab::Comment => "tab.comment",
            Tab::Protect => "tab.protect",
            Tab::Form => "tab.form",
            Tab::Organize => "tab.organize",
            Tab::Convert => "tab.convert",
            Tab::Share => "tab.share",
            Tab::Review => "tab.review",
            Tab::Accessibility => "tab.accessibility",
            Tab::Bookmarks => "tab.bookmarks",
            Tab::Help => "tab.help",
        }
    }
}

/// What a command does; executed by `App::run_action`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Print,
    Save,
    SaveAs,
    Undo,
    Redo,
    TypewriterTool,
    HighlightTool,
    UnderlineTool,
    StrikeoutTool,
    StickyNoteTool,
    CalloutTool,
    AttachTool,
    /// Comments of the document as files (#102).
    ImportComments,
    ExportComments,
    SummariseComments,
    FlattenComments,
    /// Rectangle, Oval, Line or Arrow (#97).
    ShapeTool(ShapeKind),
    EraserTool,
    Stamps,
    AddImage,
    Cut,
    Copy,
    Paste,
    Delete,
    RecentFiles,
    CloseTab,
    Preferences,
    Exit,
    About,
    /// The list of the keyboard shortcuts, where they are changed (#117).
    Shortcuts,
    CheckUpdates,
    DefaultApp,
    ZoomIn,
    ZoomOut,
    ActualSize,
    /// The Snapshot and the Zoom tool and the loupe (#115).
    SnapshotTool,
    ZoomTool,
    Loupe,
    FitPage,
    FitWidth,
    SinglePage,
    ContinuousScroll,
    /// Two pages side by side, one spread at a time / scrolling, the cover page alone (#112).
    TwoPages,
    TwoPagesContinuous,
    CoverPage,
    /// Right-to-left spreads in the two-page modes (#158).
    RightToLeft,
    /// Rotate View: the pages turned on the screen, the file not changed (#113).
    RotateViewCw,
    RotateViewCcw,
    RotateViewReset,
    /// Split View: two views of the document, one above the other / side by side (#114).
    SplitHorizontal,
    SplitVertical,
    RemoveSplit,
    NextPage,
    PrevPage,
    FirstPage,
    LastPage,
    /// Back / Forward through the places the view jumped from (#93).
    NavBack,
    NavForward,
    /// A bookmark for the place in view (#94).
    AddBookmark,
    /// The Link tool, links to the web addresses of the text, link borders (#96).
    LinkTool,
    LinkUrls,
    LinkBorders,
    /// Bookmarks as text (#95).
    ImportBookmarks,
    /// Generate bookmarks from headings, a table of contents or the pages (#85).
    GenerateBookmarks,
    CopyBookmarks,
    ExportBookmarks,
    DeleteAllBookmarks,
    NextTab,
    PrevTab,
    ToggleSidePane,
    /// Only the tab names of the ribbon are shown (#117).
    ToggleRibbon,
    /// View → Full Screen and Presentation (#116).
    ToggleFullScreen,
    Presentation,
    HandTool,
    SelectTextTool,
    SelectAll,
    SelectPage,
    RotateLeft,
    RotateRight,
    DeletePages,
    InsertPages,
    ReplacePages,
    DuplicatePages,
    NumberPages,
    CropPages,
    HeaderFooter,
    Watermark,
    Bates,
    BlankPage,
    ExtractPages,
    SplitDocument,
    MergeFiles,
    CleanCopy,
    /// The Share tab (#118): the file of the document by e-mail, on the clipboard, in its
    /// program, in its folder.
    ShareEmail,
    ShareCopyFile,
    ShareOpenDefault,
    ShareOpenWith,
    ShareShowInFolder,
    Security,
    ExportImages,
    Ocr,
    Enhance,
    Scan,
    Find,
    FindNext,
    FindPrev,
    DarkPages,
    DarkKeepImages,
    HighlightFields,
}

/// What the enabled / checked predicates may look at. Extended as features need it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandState {
    /// A document is open in the active tab.
    pub has_document: bool,
    /// ... and its file is there to be sent or opened (not a copy recovered after a crash, #118).
    pub has_file: bool,
    /// The view mode of the active document (single / continuous, one or two pages).
    pub view: ViewMode,
    /// The two-page modes show the first page alone (View → Show Cover Page).
    pub two_page_cover: bool,
    /// The two-page modes show the earlier page on the right (View → Right-to-Left Spreads).
    pub right_to_left: bool,
    /// The view of the active document is turned (View → Rotate View, #113).
    pub view_turned: bool,
    /// How the view of the active document is split (View → Split View, #114).
    pub split: Option<SplitDir>,
    /// Number of the page shown (0-based) and the number of pages.
    pub page: usize,
    pub page_count: usize,
    /// Number of document tabs.
    pub tab_count: usize,
    /// The side pane (Bookmarks / Thumbnails / ...) is shown.
    pub side_pane_visible: bool,
    /// The ribbon is minimised to the tab names (#117).
    pub ribbon_minimized: bool,
    /// The window shows the document on the whole screen / as a presentation (#116).
    pub full_screen: bool,
    pub presenting: bool,
    /// The Select Text tool is active.
    pub select_text: bool,
    /// The Typewriter tool is active (none of these: the Hand tool).
    pub typewriter: bool,
    /// The Highlight, Underline or Strikeout tool is active.
    pub highlight: bool,
    pub underline: bool,
    pub strikeout: bool,
    /// The Sticky Note tool is active.
    pub sticky_note: bool,
    pub callout: bool,
    pub attach: bool,
    /// The shape tool that is active (#97, #98).
    pub shape: Option<ShapeKind>,
    /// The Eraser is active (#98).
    pub eraser: bool,
    /// The Stamp tool is active (#99).
    pub stamp: bool,
    /// The Link tool is active (#96).
    pub link_tool: bool,
    /// View → Show Link Borders is on.
    pub link_borders: bool,
    /// The Snapshot / Zoom tool is active, the loupe is shown (#115).
    pub snapshot_tool: bool,
    pub zoom_tool: bool,
    pub loupe: bool,
    /// The document has changes that are not saved (and no save is on its way).
    pub can_save: bool,
    /// The document has changes that are not saved (a save may be on its way, #160).
    pub unsaved: bool,
    /// The permissions of the document allow changing its pages (#16).
    pub pages_allowed: bool,
    /// The permissions of the document forbid printing / copying (#81).
    pub print_denied: bool,
    pub copy_denied: bool,
    /// What the clipboard commands can do now (#101).
    pub can_cut: bool,
    pub can_copy: bool,
    pub can_paste: bool,
    pub can_delete: bool,
    /// The view of the document can go back / forward to a place it jumped from (#93).
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// There is a change to undo / redo.
    pub can_undo: bool,
    pub can_redo: bool,
    /// The active document is shown with inverted lightness (night reading) and whether the
    /// pictures keep their colours then.
    pub dark_pages: bool,
    pub dark_keep_images: bool,
    /// Form fields are shown on a coloured background (#15).
    pub highlight_fields: bool,
}

/// Where a keyboard shortcut works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutScope {
    /// Always (Ctrl+O, F3, Ctrl+Tab ...): nothing a text field needs.
    Global,
    /// Only while no text field has focus: the shortcut is a key a text field uses itself (PageUp,
    /// Ctrl+End ...), so it must stay with the field.
    Viewer,
}

/// Whether a text field handles `shortcut` itself (so a `Global` command must not use it): keys
/// without a modifier (except the function keys), Ctrl+Home / End and the editing keys.
pub fn text_field_uses(shortcut: &KeyboardShortcut) -> bool {
    let plain = shortcut.modifiers == Modifiers::NONE || shortcut.modifiers == Modifiers::SHIFT;
    let function_key = matches!(
        shortcut.logical_key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
    );
    if plain {
        return !function_key;
    }
    shortcut.modifiers.matches_logically(Modifiers::COMMAND)
        && matches!(
            shortcut.logical_key,
            Key::Home | Key::End | Key::A | Key::C | Key::X | Key::V | Key::Z | Key::Y
        )
}

pub struct Command {
    /// Stable id, e.g. "file.exit" (used by the configuration of shortcuts, the command line …).
    pub id: &'static str,
    /// Translation key of the label.
    pub label: &'static str,
    /// Id of the SVG icon of the ribbon (#5); empty = none.
    pub icon: &'static str,
    pub tab: Tab,
    /// Translation key of the ribbon group the command belongs to.
    pub group: &'static str,
    pub shortcut: Option<KeyboardShortcut>,
    /// Where the shortcut works (see [`ShortcutScope`]).
    pub scope: ShortcutScope,
    pub enabled: fn(&CommandState) -> bool,
    /// For commands that are a state (view mode): whether it is on now.
    pub checked: Option<fn(&CommandState) -> bool>,
    pub action: Action,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Command({})", self.id)
    }
}

/// Commands are the same when their ids are.
impl PartialEq for Command {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Command {}

/// The ribbon groups drawn as small icon buttons in two rows, without labels (#137): the
/// groups of related commands that would take much width as large buttons.
pub const SMALL_GROUPS: &[(Tab, &str)] = &[
    (Tab::View, "group.zoom"),
    (Tab::View, "group.navigate"),
    (Tab::Comment, "group.markup"),
    (Tab::Comment, "group.shapes"),
];

/// Whether the group `group` of `tab` shows small icon buttons.
pub fn small_group(tab: Tab, group: &str) -> bool {
    SMALL_GROUPS.iter().any(|(t, g)| *t == tab && *g == group)
}

fn always(_: &CommandState) -> bool {
    true
}

/// The file association is a Windows registry matter.
fn windows_only(_: &CommandState) -> bool {
    cfg!(windows)
}

fn has_document(s: &CommandState) -> bool {
    s.has_document
}

fn has_document_or_full_screen(s: &CommandState) -> bool {
    s.has_document || s.full_screen
}

/// Printing needs a document and the Windows print system.
fn can_print(s: &CommandState) -> bool {
    s.has_document && cfg!(windows) && !s.print_denied
}

/// Pictures of the pages are "copying text and graphics" (#81).
fn can_export(s: &CommandState) -> bool {
    s.has_document && !s.copy_denied
}

/// Scanning needs a scanner backend: WIA, so Windows.
fn can_scan(_: &CommandState) -> bool {
    cfg!(windows)
}

/// The Share commands act on the file of the document (#118).
fn has_file(s: &CommandState) -> bool {
    s.has_file
}

/// The file goes on the clipboard through the Windows shell, and only as it is saved: with
/// unsaved changes the command is off, like the entry of the tab menu (#160).
fn can_copy_file(s: &CommandState) -> bool {
    copy_file_why(
        crate::shellfile::SUPPORTED,
        s.has_document,
        s.has_file,
        s.unsaved,
    )
    .is_none()
}

/// Why *Copy File* is not possible (`None`: it is), as a translation key. The one rule of the
/// Share tab, the quick access toolbar and the tab menu (#160). `has_file`: the document has a
/// file of its own to copy.
pub fn copy_file_why(
    supported: bool,
    has_document: bool,
    has_file: bool,
    unsaved: bool,
) -> Option<&'static str> {
    if !supported {
        Some("tabmenu.windows_only")
    } else if !has_document {
        Some("command.no_document")
    } else if unsaved {
        Some("tabmenu.save_first")
    } else if !has_file {
        Some("share.no_file")
    } else {
        None
    }
}

/// Why a command is disabled now, as a translation key (`None`: it is enabled, or there is
/// nothing more to say than its label). Shown under the label in the tooltip of the ribbon and
/// the quick access toolbar (#160). Keyed by the action where the reason is special; the rest
/// get "open a document" when a document is all they miss.
pub fn disabled_reason(c: &Command, s: &CommandState) -> Option<&'static str> {
    if (c.enabled)(s) {
        return None;
    }
    let windows = cfg!(windows);
    match c.action {
        Action::ShareCopyFile => copy_file_why(
            crate::shellfile::SUPPORTED,
            s.has_document,
            s.has_file,
            s.unsaved,
        ),
        Action::ShareOpenWith if !windows => Some("tabmenu.windows_only"),
        Action::ShareEmail
        | Action::ShareOpenDefault
        | Action::ShareOpenWith
        | Action::ShareShowInFolder => {
            if !s.has_document {
                Some("command.no_document")
            } else if !s.has_file {
                Some("share.no_file")
            } else {
                None
            }
        }
        Action::Print if !windows => Some("tabmenu.windows_only"),
        Action::Print if s.has_document && s.print_denied => Some("print.err.denied"),
        Action::ExportImages if s.has_document && s.copy_denied => Some("convert.err.denied"),
        Action::Scan if !windows => Some("tabmenu.windows_only"),
        _ if !s.has_document => {
            // Only when a document is what the command misses.
            let with_document = CommandState {
                has_document: true,
                ..*s
            };
            (c.enabled)(&with_document).then_some("command.no_document")
        }
        _ => None,
    }
}

/// The "Open with" dialog is a Windows one.
fn can_open_with(s: &CommandState) -> bool {
    s.has_file && cfg!(windows)
}

fn has_tab(s: &CommandState) -> bool {
    s.tab_count > 0
}

fn has_tabs_to_switch(s: &CommandState) -> bool {
    s.tab_count > 1
}

/// The page (or spread, in the two-page modes) `delta` away is another one.
fn can_step(s: &CommandState, delta: isize) -> bool {
    let two = s.view.two_pages();
    s.has_document
        && view::step_spread(s.page, delta, s.page_count, two, s.two_page_cover) != s.page
}

fn has_prev_page(s: &CommandState) -> bool {
    can_step(s, -1)
}

fn can_add_bookmark(s: &CommandState) -> bool {
    s.has_document && s.pages_allowed
}

fn can_go_back(s: &CommandState) -> bool {
    s.can_go_back
}

fn can_go_forward(s: &CommandState) -> bool {
    s.can_go_forward
}

fn has_next_page(s: &CommandState) -> bool {
    can_step(s, 1)
}

fn is_continuous(s: &CommandState) -> bool {
    s.view == ViewMode::Continuous
}

fn is_single(s: &CommandState) -> bool {
    s.view == ViewMode::Single
}

fn is_two_pages(s: &CommandState) -> bool {
    s.view == ViewMode::TwoPages
}

fn is_two_pages_continuous(s: &CommandState) -> bool {
    s.view == ViewMode::TwoPagesContinuous
}

/// The cover page option matters only in the two-page modes.
fn has_two_pages(s: &CommandState) -> bool {
    s.has_document && s.view.two_pages()
}

fn is_cover_page(s: &CommandState) -> bool {
    s.two_page_cover
}

fn is_right_to_left(s: &CommandState) -> bool {
    s.right_to_left
}

/// Reset View Rotation: only when the view is turned.
fn is_view_turned(s: &CommandState) -> bool {
    s.has_document && s.view_turned
}

fn is_split_horizontal(s: &CommandState) -> bool {
    s.split == Some(SplitDir::Horizontal)
}

fn is_split_vertical(s: &CommandState) -> bool {
    s.split == Some(SplitDir::Vertical)
}

/// Remove Split: only when the view is split.
fn is_split(s: &CommandState) -> bool {
    s.has_document && s.split.is_some()
}

fn is_select_text(s: &CommandState) -> bool {
    s.select_text
}

fn is_hand(s: &CommandState) -> bool {
    !(s.select_text
        || s.typewriter
        || s.highlight
        || s.underline
        || s.strikeout
        || s.sticky_note
        || s.callout
        || s.attach
        || s.shape.is_some()
        || s.link_tool
        || s.eraser
        || s.snapshot_tool
        || s.zoom_tool
        || s.stamp)
}

fn is_rectangle(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Rectangle)
}

fn is_oval(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Oval)
}

fn is_line(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Line)
}

fn is_arrow(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Arrow)
}

fn is_typewriter(s: &CommandState) -> bool {
    s.typewriter
}

fn is_highlight(s: &CommandState) -> bool {
    s.highlight
}

fn is_underline(s: &CommandState) -> bool {
    s.underline
}

fn is_strikeout(s: &CommandState) -> bool {
    s.strikeout
}

fn is_callout(s: &CommandState) -> bool {
    s.callout
}
fn is_attach(s: &CommandState) -> bool {
    s.attach
}
fn is_sticky_note(s: &CommandState) -> bool {
    s.sticky_note
}

fn is_pencil(s: &CommandState) -> bool {
    s.shape == Some(ShapeKind::Pencil)
}

fn is_eraser(s: &CommandState) -> bool {
    s.eraser
}

fn is_stamp(s: &CommandState) -> bool {
    s.stamp
}

fn can_cut(s: &CommandState) -> bool {
    s.can_cut
}

fn can_copy(s: &CommandState) -> bool {
    s.can_copy
}

fn can_paste(s: &CommandState) -> bool {
    s.can_paste
}

fn can_delete(s: &CommandState) -> bool {
    s.can_delete
}

fn is_link_tool(s: &CommandState) -> bool {
    s.link_tool
}

fn is_snapshot_tool(s: &CommandState) -> bool {
    s.snapshot_tool
}

fn is_zoom_tool(s: &CommandState) -> bool {
    s.zoom_tool
}

fn has_loupe(s: &CommandState) -> bool {
    s.loupe
}

fn has_link_borders(s: &CommandState) -> bool {
    s.link_borders
}

fn can_save(s: &CommandState) -> bool {
    s.can_save
}

fn can_organize(s: &CommandState) -> bool {
    s.has_document && s.pages_allowed
}

fn can_undo(s: &CommandState) -> bool {
    s.can_undo
}

fn can_redo(s: &CommandState) -> bool {
    s.can_redo
}

fn is_dark_pages(s: &CommandState) -> bool {
    s.dark_pages
}

fn is_dark_keep_images(s: &CommandState) -> bool {
    s.dark_keep_images
}

fn has_dark_pages(s: &CommandState) -> bool {
    s.has_document && s.dark_pages
}

fn is_highlight_fields(s: &CommandState) -> bool {
    s.highlight_fields
}

fn is_side_pane_visible(s: &CommandState) -> bool {
    s.side_pane_visible
}

fn is_ribbon_minimized(s: &CommandState) -> bool {
    s.ribbon_minimized
}

fn is_full_screen(s: &CommandState) -> bool {
    s.full_screen
}

fn is_presenting(s: &CommandState) -> bool {
    s.presenting
}

const fn key(modifiers: Modifiers, key: Key) -> Option<KeyboardShortcut> {
    Some(KeyboardShortcut::new(modifiers, key))
}

#[allow(clippy::too_many_arguments)] // a table row; named arguments would only repeat the fields
const fn cmd(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    tab: Tab,
    group: &'static str,
    shortcut: Option<KeyboardShortcut>,
    enabled: fn(&CommandState) -> bool,
    checked: Option<fn(&CommandState) -> bool>,
    action: Action,
) -> Command {
    Command {
        id,
        label,
        icon,
        tab,
        group,
        shortcut,
        scope: ShortcutScope::Global,
        enabled,
        checked,
        action,
    }
}

impl Command {
    /// The shortcut is a key a text field uses too: it works only while no text field has focus.
    const fn viewer(mut self) -> Self {
        self.scope = ShortcutScope::Viewer;
        self
    }
}

pub const COMMANDS: &[Command] = &[
    cmd(
        "file.open",
        "menu.file.open",
        "open",
        Tab::Home,
        "group.file",
        key(Modifiers::COMMAND, Key::O),
        always,
        None,
        Action::Open,
    ),
    cmd(
        "file.save",
        "menu.file.save",
        "save",
        Tab::Home,
        "group.file",
        key(Modifiers::COMMAND, Key::S),
        can_save,
        None,
        Action::Save,
    ),
    cmd(
        "file.save_as",
        "menu.file.save_as",
        "save_as",
        Tab::Home,
        "group.file",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::S),
        has_document,
        None,
        Action::SaveAs,
    ),
    cmd(
        "file.clean_copy",
        "menu.file.clean_copy",
        "clean_copy",
        Tab::Home,
        "group.file",
        None,
        has_document,
        None,
        Action::CleanCopy,
    ),
    cmd(
        "edit.cut",
        "menu.cut",
        "cut",
        Tab::Home,
        "group.clipboard",
        key(Modifiers::COMMAND, Key::X),
        can_cut,
        None,
        Action::Cut,
    )
    .viewer(),
    cmd(
        "edit.copy",
        "menu.copy",
        "copy",
        Tab::Home,
        "group.clipboard",
        key(Modifiers::COMMAND, Key::C),
        can_copy,
        None,
        Action::Copy,
    )
    .viewer(),
    cmd(
        "edit.paste",
        "menu.paste",
        "paste",
        Tab::Home,
        "group.clipboard",
        key(Modifiers::COMMAND, Key::V),
        can_paste,
        None,
        Action::Paste,
    )
    .viewer(),
    cmd(
        "edit.delete",
        "menu.delete",
        "trash",
        Tab::Home,
        "group.clipboard",
        None,
        can_delete,
        None,
        Action::Delete,
    ),
    cmd(
        "protect.security",
        "protect.security",
        "security",
        Tab::Protect,
        "group.security",
        None,
        has_document,
        None,
        Action::Security,
    ),
    cmd(
        "convert.images",
        "convert.images",
        "export_images",
        Tab::Convert,
        "group.export",
        None,
        can_export,
        None,
        Action::ExportImages,
    ),
    cmd(
        "convert.ocr",
        "convert.ocr",
        "ocr",
        Tab::Convert,
        "group.export",
        None,
        has_document,
        None,
        Action::Ocr,
    ),
    cmd(
        "convert.scan",
        "convert.scan",
        "scan",
        Tab::Convert,
        "group.scan",
        None,
        can_scan,
        None,
        Action::Scan,
    ),
    cmd(
        "convert.enhance",
        "convert.enhance",
        "scan",
        Tab::Convert,
        "group.scan",
        None,
        has_document,
        None,
        Action::Enhance,
    ),
    cmd(
        "file.print",
        "menu.file.print",
        "print",
        Tab::Home,
        "group.file",
        key(Modifiers::COMMAND, Key::P),
        can_print,
        None,
        Action::Print,
    ),
    cmd(
        "file.recent",
        "menu.file.recent",
        "recent",
        Tab::Home,
        "group.file",
        None,
        always,
        None,
        Action::RecentFiles,
    ),
    cmd(
        "file.close",
        "menu.file.close",
        "close",
        Tab::Home,
        "group.file",
        key(Modifiers::COMMAND, Key::W),
        has_tab,
        None,
        Action::CloseTab,
    ),
    cmd(
        "edit.undo",
        "edit.undo",
        "undo",
        Tab::Home,
        "group.edit",
        key(Modifiers::COMMAND, Key::Z),
        can_undo,
        None,
        Action::Undo,
    )
    .viewer(),
    cmd(
        "edit.redo",
        "edit.redo",
        "redo",
        Tab::Home,
        "group.edit",
        key(Modifiers::COMMAND, Key::Y),
        can_redo,
        None,
        Action::Redo,
    )
    .viewer(),
    cmd(
        "tool.typewriter",
        "tool.typewriter",
        "typewriter",
        Tab::Comment,
        "group.annotate",
        None,
        has_document,
        Some(is_typewriter),
        Action::TypewriterTool,
    ),
    cmd(
        "tool.sticky_note",
        "tool.sticky_note",
        "sticky_note",
        Tab::Comment,
        "group.annotate",
        None,
        has_document,
        Some(is_sticky_note),
        Action::StickyNoteTool,
    ),
    cmd(
        "tool.callout",
        "tool.callout",
        "callout",
        Tab::Comment,
        "group.annotate",
        None,
        has_document,
        Some(is_callout),
        Action::CalloutTool,
    ),
    cmd(
        "tool.attach",
        "tool.attach",
        "attach",
        Tab::Comment,
        "group.annotate",
        None,
        has_document,
        Some(is_attach),
        Action::AttachTool,
    ),
    cmd(
        "tool.link",
        "tool.link",
        "link",
        Tab::Comment,
        "group.links",
        None,
        can_add_bookmark,
        Some(is_link_tool),
        Action::LinkTool,
    ),
    cmd(
        "link.add_urls",
        "link.add_urls",
        "link_urls",
        Tab::Comment,
        "group.links",
        None,
        can_add_bookmark,
        None,
        Action::LinkUrls,
    ),
    cmd(
        "tool.highlight",
        "tool.highlight",
        "highlight",
        Tab::Comment,
        "group.markup",
        None,
        has_document,
        Some(is_highlight),
        Action::HighlightTool,
    ),
    cmd(
        "tool.underline",
        "tool.underline",
        "underline",
        Tab::Comment,
        "group.markup",
        None,
        has_document,
        Some(is_underline),
        Action::UnderlineTool,
    ),
    cmd(
        "tool.strikeout",
        "tool.strikeout",
        "strikeout",
        Tab::Comment,
        "group.markup",
        None,
        has_document,
        Some(is_strikeout),
        Action::StrikeoutTool,
    ),
    cmd(
        "tool.rectangle",
        "tool.rectangle",
        "rectangle",
        Tab::Comment,
        "group.shapes",
        None,
        has_document,
        Some(is_rectangle),
        Action::ShapeTool(ShapeKind::Rectangle),
    ),
    cmd(
        "tool.oval",
        "tool.oval",
        "oval",
        Tab::Comment,
        "group.shapes",
        None,
        has_document,
        Some(is_oval),
        Action::ShapeTool(ShapeKind::Oval),
    ),
    cmd(
        "tool.line",
        "tool.line",
        "line",
        Tab::Comment,
        "group.shapes",
        None,
        has_document,
        Some(is_line),
        Action::ShapeTool(ShapeKind::Line),
    ),
    cmd(
        "tool.arrow",
        "tool.arrow",
        "arrow",
        Tab::Comment,
        "group.shapes",
        None,
        has_document,
        Some(is_arrow),
        Action::ShapeTool(ShapeKind::Arrow),
    ),
    cmd(
        "tool.pencil",
        "tool.pencil",
        "pencil",
        Tab::Comment,
        "group.drawing",
        None,
        has_document,
        Some(is_pencil),
        Action::ShapeTool(ShapeKind::Pencil),
    ),
    cmd(
        "tool.eraser",
        "tool.eraser",
        "eraser",
        Tab::Comment,
        "group.drawing",
        None,
        has_document,
        Some(is_eraser),
        Action::EraserTool,
    ),
    cmd(
        "tool.stamp",
        "tool.stamp",
        "stamp",
        Tab::Comment,
        "group.stamps",
        None,
        has_document,
        Some(is_stamp),
        Action::Stamps,
    ),
    cmd(
        "stamp.add_image",
        "stamp.add_image",
        "photo",
        Tab::Comment,
        "group.stamps",
        None,
        has_document,
        None,
        Action::AddImage,
    ),
    cmd(
        "comments.import",
        "comments.import",
        "import_comments",
        Tab::Comment,
        "group.manage",
        None,
        has_document,
        None,
        Action::ImportComments,
    ),
    cmd(
        "comments.export",
        "comments.export",
        "export_comments",
        Tab::Comment,
        "group.manage",
        None,
        has_document,
        None,
        Action::ExportComments,
    ),
    cmd(
        "comments.summary",
        "comments.summary",
        "summary",
        Tab::Comment,
        "group.manage",
        None,
        has_document,
        None,
        Action::SummariseComments,
    ),
    cmd(
        "comments.flatten",
        "comments.flatten",
        "flatten",
        Tab::Comment,
        "group.manage",
        None,
        has_document,
        None,
        Action::FlattenComments,
    ),
    cmd(
        "tool.hand",
        "tool.hand",
        "hand",
        Tab::Home,
        "group.tools",
        None,
        has_document,
        Some(is_hand),
        Action::HandTool,
    ),
    cmd(
        "tool.select_text",
        "tool.select_text",
        "select_text",
        Tab::Home,
        "group.tools",
        None,
        has_document,
        Some(is_select_text),
        Action::SelectTextTool,
    ),
    // Before Ctrl+A: a shortcut without Shift also matches the key with Shift.
    cmd(
        "edit.select_page",
        "edit.select_page",
        "select_page",
        Tab::Home,
        "group.tools",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::A),
        has_document,
        None,
        Action::SelectPage,
    )
    .viewer(),
    cmd(
        "edit.select_all",
        "edit.select_all",
        "select_all",
        Tab::Home,
        "group.tools",
        key(Modifiers::COMMAND, Key::A),
        has_document,
        None,
        Action::SelectAll,
    )
    .viewer(),
    cmd(
        "find.find",
        "find.find",
        "search",
        Tab::Home,
        "group.find",
        key(Modifiers::COMMAND, Key::F),
        always, // a folder can be searched without any document
        None,
        Action::Find,
    ),
    cmd(
        "find.prev",
        "find.prev",
        "prev_page",
        Tab::Home,
        "group.find",
        key(Modifiers::SHIFT, Key::F3),
        has_document,
        None,
        Action::FindPrev,
    ),
    cmd(
        "find.next",
        "find.next",
        "next_page",
        Tab::Home,
        "group.find",
        key(Modifiers::NONE, Key::F3),
        has_document,
        None,
        Action::FindNext,
    ),
    cmd(
        "app.preferences",
        "menu.file.preferences",
        "settings",
        Tab::Home,
        "group.application",
        key(Modifiers::COMMAND, Key::K),
        always,
        None,
        Action::Preferences,
    ),
    cmd(
        "file.exit",
        "menu.file.exit",
        "exit",
        Tab::Home,
        "group.application",
        key(Modifiers::COMMAND, Key::Q),
        always,
        None,
        Action::Exit,
    ),
    cmd(
        "view.zoom_in",
        "menu.view.zoom_in",
        "zoom_in",
        Tab::View,
        "group.zoom",
        None,
        has_document,
        None,
        Action::ZoomIn,
    ),
    cmd(
        "view.zoom_out",
        "menu.view.zoom_out",
        "zoom_out",
        Tab::View,
        "group.zoom",
        None,
        has_document,
        None,
        Action::ZoomOut,
    ),
    cmd(
        "view.actual_size",
        "menu.view.actual_size",
        "actual_size",
        Tab::View,
        "group.zoom",
        key(Modifiers::COMMAND, Key::Num1),
        has_document,
        None,
        Action::ActualSize,
    ),
    cmd(
        "view.fit_page",
        "menu.view.fit_page",
        "fit_page",
        Tab::View,
        "group.zoom",
        key(Modifiers::COMMAND, Key::Num2),
        has_document,
        None,
        Action::FitPage,
    ),
    cmd(
        "view.fit_width",
        "menu.view.fit_width",
        "fit_width",
        Tab::View,
        "group.zoom",
        key(Modifiers::COMMAND, Key::Num3),
        has_document,
        None,
        Action::FitWidth,
    ),
    cmd(
        "tool.snapshot",
        "tool.snapshot",
        "snapshot",
        Tab::View,
        "group.view_tools",
        None,
        has_document,
        Some(is_snapshot_tool),
        Action::SnapshotTool,
    ),
    cmd(
        "tool.zoom",
        "tool.zoom",
        "zoom_area",
        Tab::View,
        "group.view_tools",
        None,
        has_document,
        Some(is_zoom_tool),
        Action::ZoomTool,
    ),
    cmd(
        "view.loupe",
        "view.loupe",
        "loupe",
        Tab::View,
        "group.view_tools",
        None,
        has_document,
        Some(has_loupe),
        Action::Loupe,
    ),
    cmd(
        "view.single_page",
        "menu.view.single_page",
        "single_page",
        Tab::View,
        "group.page_display",
        None,
        has_document,
        Some(is_single),
        Action::SinglePage,
    ),
    cmd(
        "view.continuous",
        "menu.view.continuous",
        "continuous",
        Tab::View,
        "group.page_display",
        None,
        has_document,
        Some(is_continuous),
        Action::ContinuousScroll,
    ),
    cmd(
        "view.two_pages",
        "menu.view.two_pages",
        "two_pages",
        Tab::View,
        "group.page_display",
        None,
        has_document,
        Some(is_two_pages),
        Action::TwoPages,
    ),
    cmd(
        "view.two_pages_continuous",
        "menu.view.two_pages_continuous",
        "two_pages_continuous",
        Tab::View,
        "group.page_display",
        None,
        has_document,
        Some(is_two_pages_continuous),
        Action::TwoPagesContinuous,
    ),
    cmd(
        "view.cover_page",
        "menu.view.cover_page",
        "cover_page",
        Tab::View,
        "group.page_display",
        None,
        has_two_pages,
        Some(is_cover_page),
        Action::CoverPage,
    ),
    cmd(
        "view.right_to_left",
        "menu.view.right_to_left",
        "right_to_left",
        Tab::View,
        "group.page_display",
        None,
        has_two_pages,
        Some(is_right_to_left),
        Action::RightToLeft,
    ),
    cmd(
        "view.dark_pages",
        "menu.view.dark_pages",
        "dark_pages",
        Tab::View,
        "group.page_display",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::D),
        has_document,
        Some(is_dark_pages),
        Action::DarkPages,
    ),
    cmd(
        "view.dark_keep_images",
        "menu.view.dark_keep_images",
        "keep_images",
        Tab::View,
        "group.page_display",
        None,
        has_dark_pages,
        Some(is_dark_keep_images),
        Action::DarkKeepImages,
    ),
    cmd(
        "view.highlight_fields",
        "menu.view.highlight_fields",
        "forms",
        Tab::View,
        "group.page_display",
        None,
        has_document,
        Some(is_highlight_fields),
        Action::HighlightFields,
    ),
    cmd(
        "view.link_borders",
        "view.link_borders",
        "link",
        Tab::View,
        "group.page_display",
        None,
        always,
        Some(has_link_borders),
        Action::LinkBorders,
    ),
    // Ctrl+Shift+Plus / Minus: `handle_shortcuts` consumes the key before egui's own UI zoom
    // (Ctrl+Plus / Minus, which ignores an extra Shift) sees it at the end of the frame.
    cmd(
        "view.rotate_view_cw",
        "view.rotate_view_cw",
        "rotate_view_cw",
        Tab::View,
        "group.rotate_view",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Plus),
        has_document,
        None,
        Action::RotateViewCw,
    ),
    cmd(
        "view.rotate_view_ccw",
        "view.rotate_view_ccw",
        "rotate_view_ccw",
        Tab::View,
        "group.rotate_view",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Minus),
        has_document,
        None,
        Action::RotateViewCcw,
    ),
    cmd(
        "view.rotate_view_reset",
        "view.rotate_view_reset",
        "rotate_view_reset",
        Tab::View,
        "group.rotate_view",
        None,
        is_view_turned,
        None,
        Action::RotateViewReset,
    ),
    cmd(
        "view.split_horizontal",
        "view.split_horizontal",
        "split_horizontal",
        Tab::View,
        "group.split_view",
        None,
        has_document,
        Some(is_split_horizontal),
        Action::SplitHorizontal,
    ),
    cmd(
        "view.split_vertical",
        "view.split_vertical",
        "split_vertical",
        Tab::View,
        "group.split_view",
        None,
        has_document,
        Some(is_split_vertical),
        Action::SplitVertical,
    ),
    cmd(
        "view.remove_split",
        "view.remove_split",
        "remove_split",
        Tab::View,
        "group.split_view",
        None,
        is_split,
        None,
        Action::RemoveSplit,
    ),
    cmd(
        "view.side_pane",
        "menu.view.side_pane",
        "side_pane",
        Tab::View,
        "group.panes",
        key(Modifiers::NONE, Key::F4),
        has_document,
        Some(is_side_pane_visible),
        Action::ToggleSidePane,
    ),
    cmd(
        "view.minimize_ribbon",
        "menu.view.minimize_ribbon",
        "prev_page",
        Tab::View,
        "group.panes",
        key(Modifiers::COMMAND, Key::F1),
        always,
        Some(is_ribbon_minimized),
        Action::ToggleRibbon,
    ),
    cmd(
        "view.full_screen",
        "menu.view.full_screen",
        "fit_page",
        Tab::View,
        "group.full_screen",
        key(Modifiers::NONE, Key::F11),
        // Leaving has to work with no document too (the last one was closed).
        has_document_or_full_screen,
        Some(is_full_screen),
        Action::ToggleFullScreen,
    ),
    cmd(
        "view.presentation",
        "menu.view.presentation",
        "presentation",
        Tab::View,
        "group.full_screen",
        key(Modifiers::NONE, Key::F5),
        has_document_or_full_screen,
        Some(is_presenting),
        Action::Presentation,
    ),
    cmd(
        "nav.next_page",
        "menu.view.next_page",
        "next_page",
        Tab::View,
        "group.navigate",
        key(Modifiers::NONE, Key::PageDown),
        has_next_page,
        None,
        Action::NextPage,
    )
    .viewer(),
    cmd(
        "nav.prev_page",
        "menu.view.prev_page",
        "prev_page",
        Tab::View,
        "group.navigate",
        key(Modifiers::NONE, Key::PageUp),
        has_prev_page,
        None,
        Action::PrevPage,
    )
    .viewer(),
    cmd(
        "nav.first_page",
        "menu.view.first_page",
        "first_page",
        Tab::View,
        "group.navigate",
        key(Modifiers::COMMAND, Key::Home),
        has_prev_page,
        None,
        Action::FirstPage,
    )
    .viewer(),
    cmd(
        "nav.last_page",
        "menu.view.last_page",
        "last_page",
        Tab::View,
        "group.navigate",
        key(Modifiers::COMMAND, Key::End),
        has_next_page,
        None,
        Action::LastPage,
    )
    .viewer(),
    cmd(
        "bookmark.add",
        "bookmarks.add",
        "bookmarks",
        Tab::Bookmarks,
        "group.bookmarks",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::B),
        can_add_bookmark,
        None,
        Action::AddBookmark,
    ),
    cmd(
        "bookmark.generate",
        "bookmarks.generate",
        "bookmarks",
        Tab::Bookmarks,
        "group.bookmarks",
        None,
        can_add_bookmark,
        None,
        Action::GenerateBookmarks,
    ),
    cmd(
        "bookmark.import",
        "bookmarks.import",
        "insert_pages",
        Tab::Bookmarks,
        "group.bookmarks",
        None,
        can_add_bookmark,
        None,
        Action::ImportBookmarks,
    ),
    cmd(
        "bookmark.export",
        "bookmarks.export",
        "extract_pages",
        Tab::Bookmarks,
        "group.bookmarks",
        None,
        has_document,
        None,
        Action::ExportBookmarks,
    ),
    cmd(
        "bookmark.copy_text",
        "bookmarks.copy_text",
        "copy",
        Tab::Bookmarks,
        "group.bookmarks",
        None,
        has_document,
        None,
        Action::CopyBookmarks,
    ),
    cmd(
        "bookmark.delete_all",
        "bookmarks.delete_all",
        "delete_pages",
        Tab::Bookmarks,
        "group.bookmarks",
        None,
        can_add_bookmark,
        None,
        Action::DeleteAllBookmarks,
    ),
    cmd(
        "nav.back",
        "menu.view.back",
        "nav_back",
        Tab::View,
        "group.navigate",
        key(Modifiers::ALT, Key::ArrowLeft),
        can_go_back,
        None,
        Action::NavBack,
    ),
    cmd(
        "nav.forward",
        "menu.view.forward",
        "nav_forward",
        Tab::View,
        "group.navigate",
        key(Modifiers::ALT, Key::ArrowRight),
        can_go_forward,
        None,
        Action::NavForward,
    ),
    cmd(
        "nav.prev_tab",
        "menu.view.prev_tab",
        "prev_tab",
        Tab::View,
        "group.navigate",
        key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Tab),
        has_tabs_to_switch,
        None,
        Action::PrevTab,
    ),
    cmd(
        "nav.next_tab",
        "menu.view.next_tab",
        "next_tab",
        Tab::View,
        "group.navigate",
        key(Modifiers::COMMAND, Key::Tab),
        has_tabs_to_switch,
        None,
        Action::NextTab,
    ),
    cmd(
        "help.about",
        "menu.help.about",
        "info",
        Tab::Help,
        "group.help",
        key(Modifiers::NONE, Key::F1),
        always,
        None,
        Action::About,
    ),
    cmd(
        "help.shortcuts",
        "menu.help.shortcuts",
        "settings",
        Tab::Help,
        "group.help",
        None,
        always,
        None,
        Action::Shortcuts,
    ),
    cmd(
        "help.updates",
        "menu.help.updates",
        "recent",
        Tab::Help,
        "group.help",
        None,
        always,
        None,
        Action::CheckUpdates,
    ),
    cmd(
        "help.default_app",
        "menu.help.default_app",
        "settings",
        Tab::Help,
        "group.help",
        None,
        windows_only,
        None,
        Action::DefaultApp,
    ),
    cmd(
        "pages.rotate_left",
        "organize.rotate_left",
        "rotate_left",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::RotateLeft,
    ),
    cmd(
        "pages.rotate_right",
        "organize.rotate_right",
        "rotate_right",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::RotateRight,
    ),
    cmd(
        "pages.delete",
        "organize.delete",
        "delete_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::DeletePages,
    ),
    cmd(
        "pages.insert",
        "organize.insert",
        "insert_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::InsertPages,
    ),
    cmd(
        "share.email",
        "share.email",
        "send_mail",
        Tab::Share,
        "group.share",
        None,
        has_file,
        None,
        Action::ShareEmail,
    ),
    cmd(
        "share.copy_file",
        "share.copy_file",
        "copy",
        Tab::Share,
        "group.share",
        None,
        can_copy_file,
        None,
        Action::ShareCopyFile,
    ),
    cmd(
        "share.open_default",
        "share.open_default",
        "open_default",
        Tab::Share,
        "group.share",
        None,
        has_file,
        None,
        Action::ShareOpenDefault,
    ),
    cmd(
        "share.open_with",
        "share.open_with",
        "open_with",
        Tab::Share,
        "group.share",
        None,
        can_open_with,
        None,
        Action::ShareOpenWith,
    ),
    cmd(
        "share.show_in_folder",
        "share.show_in_folder",
        "show_in_folder",
        Tab::Share,
        "group.share",
        None,
        has_file,
        None,
        Action::ShareShowInFolder,
    ),
    cmd(
        "pages.replace",
        "organize.replace",
        "replace_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::ReplacePages,
    ),
    cmd(
        "pages.duplicate",
        "organize.duplicate",
        "duplicate_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::DuplicatePages,
    ),
    cmd(
        "pages.number",
        "organize.number",
        "number_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::NumberPages,
    ),
    cmd(
        "pages.crop",
        "organize.crop",
        "crop_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::CropPages,
    ),
    cmd(
        "pages.header_footer",
        "organize.header_footer",
        "header_footer",
        Tab::Organize,
        "group.marks",
        None,
        can_organize,
        None,
        Action::HeaderFooter,
    ),
    cmd(
        "pages.watermark",
        "organize.watermark",
        "watermark",
        Tab::Organize,
        "group.marks",
        None,
        can_organize,
        None,
        Action::Watermark,
    ),
    cmd(
        "pages.bates",
        "organize.bates",
        "bates",
        Tab::Organize,
        "group.marks",
        None,
        can_organize,
        None,
        Action::Bates,
    ),
    cmd(
        "pages.blank",
        "organize.blank",
        "blank_page",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::BlankPage,
    ),
    cmd(
        "pages.extract",
        "organize.extract",
        "extract_pages",
        Tab::Organize,
        "group.pages",
        None,
        can_organize,
        None,
        Action::ExtractPages,
    ),
    cmd(
        "pages.split",
        "organize.split",
        "split",
        Tab::Organize,
        "group.documents",
        None,
        can_organize,
        None,
        Action::SplitDocument,
    ),
    cmd(
        "pages.merge",
        "organize.merge",
        "merge",
        Tab::Organize,
        "group.documents",
        None,
        always,
        None,
        Action::MergeFiles,
    ),
    cmd(
        "convert.merge",
        "organize.merge",
        "merge",
        Tab::Convert,
        "group.documents",
        None,
        always,
        None,
        Action::MergeFiles,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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
}
