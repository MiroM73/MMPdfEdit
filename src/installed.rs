//! The program installed by the setup (#128, `installer\mmpdfedit.iss`): the mutex that tells setup
//! and uninstaller that it runs, and the version shown in *Installed apps* after an update from
//! inside the program.

// The pure helpers are only called by the Windows code (and tested on every platform).
#![cfg_attr(not(windows), allow(dead_code))]

/// The `AppId` of the setup. It names the entry in *Installed apps* and must never change: a setup
/// with another one would install a second copy. The same text is in `installer\mmpdfedit.iss` and
/// `scripts\manifests.ps1` (a test compares them).
pub const APP_ID: &str = "{F90F1130-1D01-4196-921A-75ABAEAA756C}";
/// The mutex every process of the program holds; `AppMutex` of the setup.
pub const RUNNING_MUTEX: &str = "MMPdfEdit.Running";

/// The entry of the installed program under `HKEY_CURRENT_USER`.
pub fn uninstall_key() -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{APP_ID}_is1")
}

/// A folder for comparing: no quotes or trailing separator, `\` separators, lower case.
fn normalize_dir(dir: &str) -> String {
    let dir = dir.trim().trim_matches('"').replace('/', "\\");
    let dir = dir.strip_prefix(r"\\?\").unwrap_or(&dir);
    dir.trim_end_matches('\\').to_lowercase()
}

/// What to write into the entry: `(major, minor)` of `version` when the entry belongs to the folder
/// of this program (`location` = `InstallLocation`) and shows another version (`shown`).
pub fn version_update(
    location: Option<&str>,
    shown: Option<&str>,
    exe_dir: &str,
    version: &str,
) -> Option<(u32, u32)> {
    if normalize_dir(location?) != normalize_dir(exe_dir) || shown == Some(version) {
        return None;
    }
    let [major, minor, _] = crate::update::parse_version(version)?;
    Some((major.try_into().ok()?, minor.try_into().ok()?))
}

/// Updates the entry `key`; `true` = it was written.
#[cfg(windows)]
fn sync_under(key: &str, exe_dir: &str, version: &str) -> std::io::Result<bool> {
    use crate::fileassoc::RegValue;
    use crate::fileassoc::os::{HKEY_CURRENT_USER, get_dword, get_string, set_dword, set_value};

    let read = |name| get_string(HKEY_CURRENT_USER, key, name);
    let Some((major, minor)) = version_update(
        read("InstallLocation").as_deref(),
        read("DisplayVersion").as_deref(),
        exe_dir,
        version,
    ) else {
        return Ok(false);
    };
    // Only the numbers the setup has written.
    for (name, number) in [
        ("MajorVersion", major),
        ("MinorVersion", minor),
        ("VersionMajor", major),
        ("VersionMinor", minor),
    ] {
        if get_dword(key, name).is_some() {
            set_dword(key, name, number)?;
        }
    }
    // The text last: until it is written, a later start tries again.
    set_value(&RegValue {
        key: key.to_owned(),
        name: "DisplayVersion".to_owned(),
        data: version.to_owned(),
    })?;
    Ok(true)
}

/// Shows the version of this program in *Installed apps* when it is the installed copy (in the
/// background). A debug build and a portable copy leave the registry alone.
pub fn sync_version() {
    #[cfg(windows)]
    {
        if cfg!(debug_assertions) || crate::portable::is_on() {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("mmpdfedit-installed".into())
            .spawn(|| {
                let Ok(exe) = std::env::current_exe() else {
                    return;
                };
                let Some(dir) = exe.parent() else {
                    return;
                };
                if let Err(e) = sync_under(
                    &uninstall_key(),
                    &dir.to_string_lossy(),
                    env!("CARGO_PKG_VERSION"),
                ) {
                    crate::diag::warn("installed", format!("version not written: {e}"));
                }
            });
    }
}

#[cfg(windows)]
fn create_mutex(name: &str) {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(security: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
    }
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated name and no security attributes. The handle is kept on purpose: the
    // mutex exists as long as the process, and the system closes it when that ends.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    }
}

/// Holds [`RUNNING_MUTEX`] until the process ends.
pub fn hold_running_mutex() {
    #[cfg(windows)]
    create_mutex(RUNNING_MUTEX);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\a\AppData\Local\Programs\MM PdfEdit";

    #[test]
    fn only_the_installed_folder_with_another_version_is_written() {
        let location = format!("{DIR}\\");
        let update = |location, shown| version_update(location, shown, DIR, "1.2.3");
        assert_eq!(update(Some(&location), Some("0.9.0")), Some((1, 2)));
        assert_eq!(
            version_update(Some(&location), None, &DIR.to_uppercase(), "1.2.3"),
            Some((1, 2))
        );
        assert_eq!(update(Some(&location), Some("1.2.3")), None, "up to date");
        assert_eq!(update(Some(r"D:\other"), Some("0.9.0")), None, "a copy");
        assert_eq!(update(None, Some("0.9.0")), None, "not installed");
    }

    /// The setup and the manifest script name the same application and mutex as the program.
    #[test]
    fn setup_and_manifests_use_the_same_names() {
        let iss = include_str!("../installer/mmpdfedit.iss");
        // Inno Setup doubles the opening brace.
        assert!(iss.contains(&format!("\nAppId={{{APP_ID}\n")));
        assert!(iss.contains(&format!("\nAppMutex={RUNNING_MUTEX}\n")));
        let manifests = include_str!("../scripts/manifests.ps1");
        assert!(manifests.contains(&format!("'{APP_ID}_is1'")));
    }

    #[cfg(windows)]
    #[test]
    fn the_entry_shows_the_new_version() {
        use crate::fileassoc::RegValue;
        use crate::fileassoc::os::{
            HKEY_CURRENT_USER, delete_tree, get_dword, get_string, set_dword, set_value,
        };

        let key = format!("Software\\MMPdfEditTest-installed-{}", std::process::id());
        let write = |name: &str, data: &str| {
            set_value(&RegValue {
                key: key.clone(),
                name: name.into(),
                data: data.into(),
            })
            .unwrap();
        };
        // No entry: nothing is created.
        assert!(!sync_under(&key, DIR, "1.2.3").unwrap());
        assert_eq!(get_string(HKEY_CURRENT_USER, &key, "DisplayVersion"), None);
        write("InstallLocation", &format!("{DIR}\\"));
        write("DisplayVersion", "0.9.0");
        set_dword(&key, "MajorVersion", 0).unwrap();
        set_dword(&key, "MinorVersion", 9).unwrap();
        assert!(!sync_under(&key, r"D:\other", "1.2.3").unwrap());
        assert!(sync_under(&key, DIR, "1.2.3").unwrap());
        assert_eq!(
            get_string(HKEY_CURRENT_USER, &key, "DisplayVersion").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(get_dword(&key, "MajorVersion"), Some(1));
        assert_eq!(get_dword(&key, "MinorVersion"), Some(2));
        assert_eq!(get_dword(&key, "VersionMajor"), None, "not added");
        delete_tree(&key).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn the_mutex_exists_while_the_process_runs() {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let name = format!("MMPdfEdit.Test-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let open = || {
            // SAFETY: a NUL-terminated name; an opened handle is closed at once.
            unsafe {
                let h = OpenMutexW(SYNCHRONIZE, 0, wide.as_ptr());
                !h.is_null() && CloseHandle(h) != 0
            }
        };
        assert!(!open());
        create_mutex(&name);
        assert!(open());
    }
}
