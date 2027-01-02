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
    /// The summary of the comments through the Print window (#136).
    PrintSummary,
    FlattenComments,
    /// The Form tab (#123): the data of the form as a file, Reset, Flatten, required fields.
    ExportFormData,
    ImportFormData,
    ResetForm,
    FlattenForm,
    HighlightRequired,
    /// Edit Form (#122): the mode that makes and arranges fields, a tool per kind of field, and the
    /// properties of the selected ones.
    EditForm,
    FormTool(crate::editing::NewField),
    FieldProperties,
    /// Align, distribute or size the selected fields (#122).
    FormArrange(crate::editing::Arrange),
    /// The Tab Order tool of Edit Form (#122).
    FormOrderTool,
    /// Duplicate the selected fields (the ribbon, the menu of a field, #122).
    FormDuplicate,
    /// Rectangle, Oval, Line or Arrow (#97).
    ShapeTool(ShapeKind),
    EraserTool,
    /// The Calibrate tool (#125); Distance, Perimeter and Area are `ShapeTool`s.
    CalibrateTool,
    Stamps,
    AddImage,
    /// Comment → Handwritten Signature… (#259): a picture of one, not a digital signature.
    Handwriting,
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
    /// Help → Open Log Folder (#126).
    OpenLogFolder,
    /// Help → Report a Problem (#126).
    ReportProblem,
    /// The search box for commands in the quick access toolbar (#209).
    QuickLaunch,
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
    /// View → Move Tab to New Window (#130).
    TabToNewWindow,
    /// View → New Window: the document in one more window (#130).
    NewWindow,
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
    /// Protect → Sanitize Document… (#111).
    Sanitize,
    /// Convert → Optimise… (#120).
    Optimise,
    /// Review → Compare Documents… (#124).
    CompareDocuments,
    /// Convert → Export to Word… (#121).
    ExportWord,
    /// Convert → Export Tables… (#258).
    ExportTables,
    /// Protect → Enter Owner Password…: unlocks the restrictions of the open document (#172).
    EnterOwnerPassword,
    Signatures,
    /// Protect → Sign Document… (#110).
    SignDocument,
    /// Protect → Redact (#108).
    RedactArea,
    RedactText,
    RedactSearch,
    RedactApply,
    RedactRemove,
    ExportImages,
    Ocr,
    Enhance,
    Scan,
    CreatePdf,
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
    /// The active document is a signed version (#173): no command that changes it runs.
    pub read_only: bool,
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
    /// Number of document tabs in the window.
    pub tab_count: usize,
    /// The system can open further main windows (#130).
    pub new_window: bool,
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
    /// The Calibrate tool is active (#125).
    pub calibrate: bool,
    /// The Stamp tool is active (#99).
    pub stamp: bool,
    /// The form tool that is active: its id (#122).
    pub form_tool: Option<&'static str>,
    /// The document cannot be given form fields: its permissions forbid changing it, or it is
    /// being printed.
    pub design_denied: bool,
    /// The Mark Area tool is active (#108).
    pub redact_tool: bool,
    /// The permissions of the document forbid changing what is on its pages (#108).
    pub redact_denied: bool,
    /// The document has marks for redaction; `None`: not known yet.
    pub redactions: Option<bool>,
    /// Form fields are selected in Edit Form mode (#122).
    pub form_selected: bool,
    /// How many of the selected fields Arrange works on: those on the page of the primary one.
    pub form_arrangeable: usize,
    /// Text of the document is selected.
    pub has_selection: bool,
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
    /// The document has form fields (#123), and its permissions forbid filling them in.
    pub has_form: bool,
    pub fill_denied: bool,
    /// Required fields are outlined (#123).
    pub highlight_required: bool,
    /// Something is forbidden by the permissions of the active document, and its owner password
    /// was not entered (#172).
    pub restricted: bool,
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

#[derive(Clone, Copy)]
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
    (Tab::Form, "group.form_arrange"),
];

/// Whether the group `group` of `tab` shows small icon buttons.
pub fn small_group(tab: Tab, group: &str) -> bool {
    SMALL_GROUPS.iter().any(|(t, g)| *t == tab && *g == group)
}

mod bookmarks_help;
mod comment;
mod display;
mod file;
mod form;
mod organize_share;
mod predicates;
mod readonly;
mod review;
mod select_find;

use predicates::*;
pub use predicates::{can_sign, copy_file_why, disabled_reason};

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

const PARTS: &[&[Command]] = &[
    file::FILE,
    comment::COMMENT,
    select_find::SELECT_FIND,
    display::DISPLAY,
    bookmarks_help::BOOKMARKS_HELP,
    organize_share::ORGANIZE_SHARE,
    form::FORM,
    review::REVIEW,
];

const fn total(parts: &[&[Command]]) -> usize {
    let (mut sum, mut i) = (0, 0);
    while i < parts.len() {
        sum += parts[i].len();
        i += 1;
    }
    sum
}

/// The parts joined in the order given (the order is behaviour: the shortcuts are consumed in it
/// and the first command wins a collision).
const fn join<const N: usize>(parts: &[&[Command]]) -> [Command; N] {
    let mut all = [parts[0][0]; N];
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        let mut j = 0;
        while j < parts[i].len() {
            all[n] = parts[i][j];
            n += 1;
            j += 1;
        }
        i += 1;
    }
    all
}

const ALL: [Command; total(PARTS)] = join(PARTS);

/// Every command, in the order of the parts (the ribbon tabs are interleaved on purpose).
pub const COMMANDS: &[Command] = &ALL;

#[cfg(test)]
mod tests;
