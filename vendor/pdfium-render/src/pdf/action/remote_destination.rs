//! Defines the [PdfActionRemoteDestination] struct, exposing functionality related to a single
//! action of type `PdfActionType::GoToDestinationInRemoteDocument`.

use crate::bindgen::FPDF_ACTION;
use crate::pdf::action::private::internal::PdfActionPrivate;
use crate::pdfium::PdfiumLibraryBindingsAccessor;
use std::marker::PhantomData;

pub struct PdfActionRemoteDestination<'a> {
    #[allow(dead_code)] // This field is not currently used, but we expect it to be in future
    handle: FPDF_ACTION,
    lifetime: PhantomData<&'a FPDF_ACTION>,
}

impl<'a> PdfActionRemoteDestination<'a> {
    #[inline]
    pub(crate) fn from_pdfium(handle: FPDF_ACTION) -> Self {
        PdfActionRemoteDestination {
            handle,
            lifetime: PhantomData,
        }
    }

    /// The file the action names (`FPDFAction_GetFilePath`, UTF-8), `None` when it has none.
    /// Added for MM PdfEdit (issue #93).
    pub fn file_path(&self) -> Option<String> {
        let length = unsafe {
            self.bindings()
                .FPDFAction_GetFilePath(self.handle, std::ptr::null_mut(), 0)
        };
        if length == 0 {
            return None;
        }
        let mut buffer = crate::utils::mem::create_byte_buffer(length as usize);
        let result = unsafe {
            self.bindings().FPDFAction_GetFilePath(
                self.handle,
                buffer.as_mut_ptr() as *mut std::os::raw::c_void,
                length,
            )
        };
        if result != length {
            return None;
        }
        std::ffi::CString::from_vec_with_nul(buffer)
            .ok()
            .and_then(|s| s.into_string().ok())
    }
}

impl<'a> PdfActionPrivate<'a> for PdfActionRemoteDestination<'a> {
    #[inline]
    fn handle(&self) -> &FPDF_ACTION {
        &self.handle
    }
}

impl<'a> PdfiumLibraryBindingsAccessor<'a> for PdfActionRemoteDestination<'a> {}

#[cfg(feature = "thread_safe")]
unsafe impl<'a> Send for PdfActionRemoteDestination<'a> {}

#[cfg(feature = "thread_safe")]
unsafe impl<'a> Sync for PdfActionRemoteDestination<'a> {}
