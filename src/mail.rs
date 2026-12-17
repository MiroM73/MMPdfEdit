//! Send a file by e-mail (#118): the default mail program opens a new message with the file
//! attached. Windows uses Simple MAPI (`MAPISendMailW`, loaded at run time from `mapi32.dll`, so a
//! system without a mail client only fails that call); other systems run `xdg-email`.
//!
//! The call may block until the mail window is closed: run [`send`] on a thread of its own.
//! A copy of a document with unsaved changes is written into a folder of the temp directory
//! ([`new_folder`]); the folder is not removed when the mail program returns (some read the
//! attachment later) but at the next start of the program ([`remove_stale`]).

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Why a mail could not be started.
#[derive(Debug)]
pub enum MailError {
    /// The user closed the mail window or login without sending (not an error to tell about).
    /// Only MAPI reports it (`xdg-email` returns at once).
    #[cfg_attr(not(windows), allow(dead_code))]
    Cancelled,
    /// MAPI or `xdg-email` is not there, or no mail program is set up; the code of the call.
    NoClient(u32),
    /// The program could not be started (`xdg-email`; Windows reports `NoClient`).
    #[cfg_attr(windows, allow(dead_code))]
    Failed(io::Error),
}

/// The folder for the temporary copies of documents sent by e-mail.
pub fn temp_root() -> PathBuf {
    std::env::temp_dir().join("MMPdfEdit").join("mail")
}

/// The name of a folder of one temporary copy: unique for the process (`counter`) and the moment.
pub fn folder_name(now: SystemTime, pid: u32, counter: u32) -> String {
    let millis = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{millis}-{pid}-{counter}")
}

/// A new empty folder under `root` for a temporary copy; the path of the copy is
/// `<folder>/<file name>`.
pub fn new_folder(root: &Path, counter: u32) -> io::Result<PathBuf> {
    let dir = root.join(folder_name(SystemTime::now(), std::process::id(), counter));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The folders directly under `root` not changed for `max_age` before `now` (files are left
/// alone).
pub fn stale_folders(root: &Path, now: SystemTime, max_age: Duration) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|changed| now.duration_since(changed).ok())
                .is_some_and(|age| age >= max_age)
        })
        .map(|e| e.path())
        .collect()
}

/// Deletes the temporary copies older than a day (at the start of the program). Returns how many
/// folders went.
pub fn remove_stale(root: &Path, now: SystemTime) -> usize {
    let day = Duration::from_secs(24 * 60 * 60);
    stale_folders(root, now, day)
        .into_iter()
        .filter(|dir| std::fs::remove_dir_all(dir).is_ok())
        .count()
}

/// Opens a new message in the mail program with `path` attached and `subject` as the subject.
pub fn send(path: &Path, subject: &str) -> Result<(), MailError> {
    imp::send(path, subject)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;

    /// `MAPI_LOGON_UI | MAPI_DIALOG`: log on with a dialog when needed, show the message window.
    const FLAGS: u32 = 0x0001 | 0x0008;
    /// A file's place in the text is not given.
    const NO_POSITION: u32 = 0xFFFF_FFFF;
    const MAPI_E_USER_ABORT: u32 = 1;
    const SUCCESS: u32 = 0;

    /// `MapiFileDescW` of `MAPI.h`.
    #[repr(C)]
    pub(super) struct MapiFileDesc {
        reserved: u32,
        flags: u32,
        pub(super) position: u32,
        path_name: *mut u16,
        file_name: *mut u16,
        file_type: *mut c_void,
    }

    /// `MapiMessageW` of `MAPI.h`. The originator and recipients are not given (the user picks
    /// them), so their pointers stay null and `MapiRecipDescW` is not declared.
    #[repr(C)]
    pub(super) struct MapiMessage {
        reserved: u32,
        subject: *mut u16,
        note_text: *mut u16,
        message_type: *mut u16,
        date_received: *mut u16,
        conversation_id: *mut u16,
        flags: u32,
        originator: *mut c_void,
        pub(super) recip_count: u32,
        pub(super) recips: *mut c_void,
        pub(super) file_count: u32,
        files: *mut MapiFileDesc,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(std::mem::size_of::<MapiFileDesc>() == 40);
        assert!(std::mem::size_of::<MapiMessage>() == 96);
    };

    /// `ULONG MAPISendMailW(LHANDLE session, ULONG_PTR ui_param, lpMapiMessageW, FLAGS, ULONG)`.
    type SendMailW = unsafe extern "system" fn(usize, usize, *mut MapiMessage, u32, u32) -> u32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    /// NUL-terminated UTF-16.
    pub(super) fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// The strings of one message; they must outlive the call that gets pointers into them.
    pub(super) struct Strings {
        pub subject: Vec<u16>,
        pub path: Vec<u16>,
        pub name: Vec<u16>,
    }

    impl Strings {
        pub fn new(path: &Path, subject: &str) -> Self {
            let name = path
                .file_name()
                .map_or_else(|| subject.to_owned(), |n| n.to_string_lossy().into_owned());
            let full = path.to_string_lossy();
            let full = full
                .strip_prefix(r"\\?\")
                .unwrap_or(&full)
                .replace('/', "\\");
            Strings {
                subject: wide(subject),
                path: wide(&full),
                name: wide(&name),
            }
        }

        /// The attachment: its full path and the name shown to the recipient.
        pub fn file(&mut self) -> MapiFileDesc {
            MapiFileDesc {
                reserved: 0,
                flags: 0,
                position: NO_POSITION,
                path_name: self.path.as_mut_ptr(),
                file_name: self.name.as_mut_ptr(),
                file_type: std::ptr::null_mut(),
            }
        }

        /// A message with the subject and the one file.
        pub fn message(&mut self, file: &mut MapiFileDesc) -> MapiMessage {
            MapiMessage {
                reserved: 0,
                subject: self.subject.as_mut_ptr(),
                note_text: std::ptr::null_mut(),
                message_type: std::ptr::null_mut(),
                date_received: std::ptr::null_mut(),
                conversation_id: std::ptr::null_mut(),
                flags: 0,
                originator: std::ptr::null_mut(),
                recip_count: 0,
                recips: std::ptr::null_mut(),
                file_count: 1,
                files: file,
            }
        }
    }

    pub(super) fn send(path: &Path, subject: &str) -> Result<(), MailError> {
        let mut strings = Strings::new(path, subject);
        let mut file = strings.file();
        let mut message = strings.message(&mut file);
        let library = wide("mapi32.dll");
        // SAFETY: `library` is a NUL-terminated wide string; a null result is handled.
        let module = unsafe { LoadLibraryW(library.as_ptr()) };
        if module.is_null() {
            return Err(MailError::NoClient(0));
        }
        // SAFETY: the name is a NUL-terminated byte string and `module` is a loaded library.
        let function = unsafe { GetProcAddress(module, c"MAPISendMailW".as_ptr().cast()) };
        let result = if function.is_null() {
            Err(MailError::NoClient(0))
        } else {
            // SAFETY: `MAPISendMailW` has this signature (MAPI.h); `message` points to a valid
            // `MapiMessageW` whose strings (`strings`) and file description (`file`) live until
            // the call returns; the session is 0 and the dialog has no owner window.
            let code = unsafe {
                std::mem::transmute::<*mut c_void, SendMailW>(function)(
                    0,
                    0,
                    &mut message,
                    FLAGS,
                    0,
                )
            };
            match code {
                SUCCESS => Ok(()),
                MAPI_E_USER_ABORT => Err(MailError::Cancelled),
                other => Err(MailError::NoClient(other)),
            }
        };
        // mapi32.dll stays loaded: some mail clients keep threads of their own running in this
        // process after `MAPISendMailW` returns, and unloading their code under them would crash.
        result
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub(super) fn send(path: &Path, subject: &str) -> Result<(), MailError> {
        let status = std::process::Command::new("xdg-email")
            .arg("--subject")
            .arg(subject)
            .arg("--attach")
            .arg(path)
            .status()
            .map_err(MailError::Failed)?;
        if status.success() {
            Ok(())
        } else {
            Err(MailError::NoClient(status.code().unwrap_or(-1) as u32))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_differ_by_counter_and_time() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_millis(1234);
        assert_eq!(folder_name(now, 7, 2), "1234-7-2");
        assert_ne!(folder_name(now, 7, 2), folder_name(now, 7, 3));
    }

    #[test]
    fn only_old_folders_are_stale_and_files_are_left() {
        let root = std::env::temp_dir().join(format!("mmpdfedit-mail-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = new_folder(&root, 1).unwrap();
        std::fs::write(dir.join("a.pdf"), b"x").unwrap();
        std::fs::write(root.join("loose.txt"), b"x").unwrap();
        let now = SystemTime::now();
        let day = Duration::from_secs(86_400);
        assert!(stale_folders(&root, now, day).is_empty());
        let later = now + day + Duration::from_secs(60);
        assert_eq!(stale_folders(&root, later, day), vec![dir.clone()]);
        assert_eq!(remove_stale(&root, now), 0);
        assert!(dir.exists());
        assert_eq!(remove_stale(&root, later), 1);
        assert!(!dir.exists());
        assert!(root.join("loose.txt").exists());
        assert!(stale_folders(&root.join("missing"), later, day).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn the_mapi_message_has_one_attachment_and_live_strings() {
        use imp::*;
        let mut strings = Strings::new(Path::new(r"C:\a b\\x.pdf"), "x.pdf");
        let mut file = strings.file();
        let message = strings.message(&mut file);
        assert_eq!(message.file_count, 1);
        assert_eq!(message.recip_count, 0);
        assert!(message.recips.is_null());
        assert_eq!(file.position, 0xFFFF_FFFF);
        assert_eq!(*strings.path.last().unwrap(), 0);
        assert_eq!(*strings.name.last().unwrap(), 0);
        assert_eq!(String::from_utf16_lossy(&strings.name[..5]), "x.pdf");
        assert_eq!(wide("ab"), vec![97, 98, 0]);
    }
}
