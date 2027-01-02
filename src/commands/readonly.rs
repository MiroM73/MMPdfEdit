//! Which commands change or save the document: those a signed version (#173) does not run.

use super::*;

impl Action {
    /// Whether the command changes the document or writes it into its file, or makes a changed one
    /// of it. A new command has to be sorted here. Copies that leave the document as it is (Save
    /// As, extracted pages, exports, printing) are no change.
    pub fn changes_document(self) -> bool {
        match self {
            Action::Save
            | Action::Undo
            | Action::Redo
            | Action::TypewriterTool
            | Action::HighlightTool
            | Action::UnderlineTool
            | Action::StrikeoutTool
            | Action::StickyNoteTool
            | Action::CalloutTool
            | Action::AttachTool
            | Action::ImportComments
            | Action::FlattenComments
            | Action::ImportFormData
            | Action::ResetForm
            | Action::FlattenForm
            | Action::EditForm
            | Action::FormTool(_)
            | Action::FieldProperties
            | Action::FormArrange(_)
            | Action::FormOrderTool
            | Action::FormDuplicate
            | Action::ShapeTool(_)
            | Action::EraserTool
            | Action::CalibrateTool
            | Action::Stamps
            | Action::AddImage
            | Action::Handwriting
            | Action::Cut
            | Action::Paste
            | Action::Delete
            | Action::AddBookmark
            | Action::LinkTool
            | Action::LinkUrls
            | Action::ImportBookmarks
            | Action::GenerateBookmarks
            | Action::DeleteAllBookmarks
            | Action::RotateLeft
            | Action::RotateRight
            | Action::DeletePages
            | Action::InsertPages
            | Action::ReplacePages
            | Action::DuplicatePages
            | Action::NumberPages
            | Action::CropPages
            | Action::HeaderFooter
            | Action::Watermark
            | Action::Bates
            | Action::BlankPage
            | Action::Security
            | Action::Sanitize
            | Action::Optimise
            | Action::SignDocument
            | Action::RedactArea
            | Action::RedactText
            | Action::RedactSearch
            | Action::RedactApply
            | Action::RedactRemove
            | Action::Ocr
            | Action::Enhance => true,
            Action::Open
            | Action::Print
            | Action::SaveAs
            | Action::ExportComments
            | Action::SummariseComments
            | Action::PrintSummary
            | Action::ExportFormData
            | Action::ExportTables
            | Action::HighlightRequired
            | Action::Copy
            | Action::RecentFiles
            | Action::CloseTab
            | Action::Preferences
            | Action::Exit
            | Action::About
            | Action::Shortcuts
            | Action::CheckUpdates
            | Action::DefaultApp
            | Action::OpenLogFolder
            | Action::ReportProblem
            | Action::QuickLaunch
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::ActualSize
            | Action::SnapshotTool
            | Action::ZoomTool
            | Action::Loupe
            | Action::FitPage
            | Action::FitWidth
            | Action::SinglePage
            | Action::ContinuousScroll
            | Action::TwoPages
            | Action::TwoPagesContinuous
            | Action::CoverPage
            | Action::RightToLeft
            | Action::RotateViewCw
            | Action::RotateViewCcw
            | Action::RotateViewReset
            | Action::SplitHorizontal
            | Action::SplitVertical
            | Action::RemoveSplit
            | Action::NextPage
            | Action::PrevPage
            | Action::FirstPage
            | Action::LastPage
            | Action::NavBack
            | Action::NavForward
            | Action::LinkBorders
            | Action::CopyBookmarks
            | Action::ExportBookmarks
            | Action::NextTab
            | Action::PrevTab
            | Action::TabToNewWindow
            | Action::NewWindow
            | Action::ToggleSidePane
            | Action::ToggleRibbon
            | Action::ToggleFullScreen
            | Action::Presentation
            | Action::HandTool
            | Action::SelectTextTool
            | Action::SelectAll
            | Action::SelectPage
            | Action::ExtractPages
            | Action::CleanCopy
            | Action::SplitDocument
            | Action::MergeFiles
            | Action::ShareEmail
            | Action::ShareCopyFile
            | Action::ShareOpenDefault
            | Action::ShareOpenWith
            | Action::ShareShowInFolder
            | Action::CompareDocuments
            | Action::ExportWord
            | Action::EnterOwnerPassword
            | Action::Signatures
            | Action::ExportImages
            | Action::Scan
            | Action::CreatePdf
            | Action::Find
            | Action::FindNext
            | Action::FindPrev
            | Action::DarkPages
            | Action::DarkKeepImages
            | Action::HighlightFields => false,
        }
    }
}

impl Command {
    /// Whether the command can be run now.
    pub fn is_enabled(&self, state: &CommandState) -> bool {
        !(state.read_only && self.action.changes_document()) && (self.enabled)(state)
    }
}
