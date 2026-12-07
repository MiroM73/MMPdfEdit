# Save and Save As with incremental update

Save writes standard annotations as an incremental update (fast, keeps signatures); Save As makes a
copy; unsaved-changes prompt on close; title shows modified state.

> **Trap (#42):** the updater closes the window by itself after installing (`app/dialogs/update.rs`); with
> unsaved changes it must ask first (or not offer to install), or they are lost.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
