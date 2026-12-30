//! The machine behind the ports of `guard`, `check-dir` and `clean-run` (native glue: reads and acts, decides nothing).

use super::handle::{self, Owned};
use super::registry::{self, Root, View};
use super::wide::{from_wide, to_wide};
use crate::checkdir::{self, DirFacts, DirInspect, UpdatesInspect, components};
use crate::guard::{self, InstallFacts, UninstallEntry, expand_local_app_data};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FileBasicInfo,
    GetFileAttributesW, GetFileInformationByHandleEx, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_INFO_CLASS, WTSDomainName, WTSFreeMemory,
    WTSQuerySessionInformationW, WTSUserName,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// The shell process of the installer's session, opened for its token; `None` when no shell runs there.
pub(super) fn shell_process_token(access: u32) -> Result<Option<Owned>, String> {
    let failed = |what: &str| {
        format!(
            "the user of the desktop could not be read: {what} (error {})",
            handle::last_error()
        )
    };
    // SAFETY: plain calls with valid out pointers.
    unsafe {
        let hwnd = GetShellWindow();
        if hwnd.is_null() {
            return Ok(None);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return Err(failed("the shell's window names no process"));
        }
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        if process.0.is_null() {
            return Err(failed("the shell could not be opened"));
        }
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process.0, access, &mut token) == 0 {
            return Err(failed("the shell's token could not be opened"));
        }
        Ok(Some(Owned(token)))
    }
}

/// One text that Windows knows of the session this runs in.
fn session_text(what: WTS_INFO_CLASS) -> Result<String, String> {
    let (mut text, mut bytes) = (std::ptr::null_mut(), 0u32);
    // SAFETY: valid out pointers; Windows gives a NUL-terminated text, which is copied and freed once.
    unsafe {
        let asked = WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            what,
            &mut text,
            &mut bytes,
        );
        if asked == 0 || text.is_null() {
            return Err(format!(
                "Windows did not say whose session this is (error {})",
                handle::last_error()
            ));
        }
        let units = std::slice::from_raw_parts(text, bytes as usize / 2);
        let said = from_wide(units);
        WTSFreeMemory(text.cast());
        Ok(said)
    }
}

/// The desktop user's SID, from the session. No program of that user has to be opened for it, which Windows may refuse.
pub fn desktop_user() -> Result<Option<String>, String> {
    let session =
        session_text(WTSUserName).and_then(|user| Ok((session_text(WTSDomainName)?, user)));
    guard::desktop_user_of(session, handle::account_sid)
}

/// Registry and file facts of this machine.
pub struct Machine {
    pub product: String,
}

impl InstallFacts for Machine {
    fn machine_key_exists(&self) -> Result<bool, String> {
        let key = registry::look(
            Root::Machine,
            &format!(r"{UNINSTALL}\{}", self.product),
            View::Wide,
        )?;
        Ok(key.is_some())
    }
    fn installer_account(&self) -> Option<String> {
        handle::current_account()
    }
    fn desktop_user(&self) -> Result<Option<String>, String> {
        desktop_user()
    }
    fn hku_subkeys(&self) -> Result<Vec<String>, String> {
        registry::user_hives()
    }
    fn uninstall_key(&self, sid: &str) -> Result<Option<UninstallEntry>, String> {
        let key = registry::look(
            Root::Users,
            &format!(r"{sid}\{UNINSTALL}\{}", self.product),
            View::Wide,
        )?;
        key.map(|k| {
            Ok(UninstallEntry {
                uninstall_string: k.string("UninstallString")?,
            })
        })
        .transpose()
    }
    fn local_app_data(&self, sid: &str) -> Result<Option<String>, String> {
        let text =
            |root: Root, path: String, name: &str| match registry::look(root, &path, View::Wide)? {
                Some(key) => key.string(name),
                None => Ok(None),
            };
        let raw = text(
            Root::Users,
            format!(r"{sid}\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders"),
            "Local AppData",
        )?;
        let profile = text(
            Root::Machine,
            format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}"),
            "ProfileImagePath",
        )?;
        Ok(raw
            .zip(profile)
            .and_then(|(raw, profile)| expand_local_app_data(&raw, &profile)))
    }
    fn file_exists(&self, path: &str) -> Result<bool, String> {
        let wide = to_wide(path);
        // SAFETY: NUL-terminated path.
        if unsafe { GetFileAttributesW(wide.as_ptr()) } != INVALID_FILE_ATTRIBUTES {
            return Ok(true);
        }
        match handle::last_error() {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
            e => Err(format!("a file could not be looked at (error {e})")),
        }
    }
    fn account_name(&self, sid: &str) -> Option<String> {
        handle::account_name(sid)
    }
}

/// The `Program Files` folders of this machine, from the registry (administrators write it; the environment is not
/// trusted). `ProgramFilesDir (x86)` only counts for a 32-bit build of this program.
fn program_files_roots() -> Vec<String> {
    let Some(key) = registry::open_read(
        Root::Machine,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion",
        View::Wide,
    ) else {
        return Vec::new();
    };
    let names: &[&str] = if cfg!(target_pointer_width = "32") {
        &["ProgramFilesDir", "ProgramFilesDir (x86)"]
    } else {
        &["ProgramFilesDir"]
    };
    names
        .iter()
        // conformance: dropped-error — a root that cannot be read is left out, and then the folders in it are refused
        .filter_map(|n| key.string(n).ok().flatten())
        .filter_map(|p| {
            handle::open_for_query(&p)
                // conformance: dropped-error — a root that cannot be opened is left out, and then the folders in it are refused
                .ok()
                .and_then(|h| handle::final_path(&h))
        })
        .collect()
}

fn strip_prefix(p: &str) -> String {
    p.strip_prefix(r"\\?\").unwrap_or(p).to_string()
}

fn full_path(path: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;
    let wide = to_wide(path);
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid buffers.
    let n = unsafe {
        GetFullPathNameW(
            wide.as_ptr(),
            buf.len() as u32,
            buf.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    (n > 0 && n < buf.len()).then(|| super::wide::from_wide(&buf[..n]))
}

fn attributes(h: &Owned) -> Option<u32> {
    let mut info = std::mem::MaybeUninit::<FILE_BASIC_INFO>::zeroed();
    // SAFETY: the buffer is a FILE_BASIC_INFO of the stated size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            h.0,
            FileBasicInfo,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    // SAFETY: initialised by the call when it succeeded.
    (ok != 0).then(|| unsafe { info.assume_init() }.FileAttributes)
}

/// The real folder rules of `check-dir`.
pub struct RealDirs;

/// Whether any folder from the drive root down to `path` (each opened without following it) is a reparse point. A short
/// 8.3 name is not one; a junction or symlink in the middle is.
pub(super) fn any_prefix_is_reparse(path: &str) -> Result<bool, String> {
    for prefix in checkdir::prefixes(path) {
        let h = handle::open_for_query(&prefix)
            .map_err(|e| format!("a folder of the path cannot be opened (error {e})"))?;
        let attrs =
            attributes(&h).ok_or("the attributes of a folder of the path could not be read")?;
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

impl DirFacts for RealDirs {
    fn program_files(&self) -> Vec<String> {
        program_files_roots()
            .iter()
            .map(|p| strip_prefix(p))
            .collect()
    }

    fn inspect(&self, dir: &str) -> Result<DirInspect, String> {
        let requested =
            full_path(dir).ok_or_else(|| "the folder name is not a valid path".to_string())?;
        match handle::open_for_query(&requested) {
            Ok(h) => {
                let canonical = strip_prefix(
                    &handle::final_path(&h).ok_or("the final path could not be read")?,
                );
                Ok(DirInspect {
                    reparse_component: any_prefix_is_reparse(&requested)?,
                    canonical,
                    exists: true,
                    owner_sid: handle::owner_sid(&h),
                })
            }
            Err(e) if e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND => {
                let parts = components(&requested);
                let (leaf, parent_parts) = parts.split_last().ok_or("the folder name is empty")?;
                let parent = parent_parts.join("\\") + "\\";
                let h = handle::open_for_query(&parent)
                    .map_err(|e| format!("the parent folder cannot be opened (error {e})"))?;
                let parent_final = strip_prefix(
                    &handle::final_path(&h).ok_or("the final path could not be read")?,
                );
                Ok(DirInspect {
                    canonical: format!("{}\\{}", parent_final.trim_end_matches('\\'), leaf),
                    exists: false,
                    reparse_component: any_prefix_is_reparse(&parent)?,
                    owner_sid: None,
                })
            }
            Err(e) => Err(format!("the folder cannot be opened (error {e})")),
        }
    }

    fn protection(&self, inspected: &DirInspect) -> Result<(), String> {
        use paddock_service::privileged::trust::verify_container;
        use paddock_service::privileged::trust_real::RealTrust;
        // The folder itself when it exists; a folder that is still to be made is judged by the one it will be made in.
        let target = if inspected.exists {
            inspected.canonical.clone()
        } else {
            let parts = components(&inspected.canonical);
            parts[..parts.len().saturating_sub(1)].join("\\") + "\\"
        };
        // S2 (test seam): with a user playing Administrators, the seeded Program Files is the root of trust and the user is shown as Administrators.
        #[cfg(feature = "test-seams")]
        if let (crate::principals::Mapping::Account { .. }, Some(root)) =
            (crate::principals::current(), program_files_roots().first())
        {
            let mut port = crate::seam_trust::SeamedTrust::new(
                RealTrust,
                &strip_prefix(root),
                crate::principals::current().clone(),
            );
            return verify_container(&mut port, &target).map_err(|e| e.to_string());
        }
        verify_container(&mut RealTrust, &target).map_err(|e| e.to_string())
    }
}

/// What is at `path` for the `updates\` rule, `None` when nothing is; `Err` when that is not known.
pub fn inspect_updates(path: &str) -> Result<Option<UpdatesInspect>, String> {
    let h = match handle::open_for_query(path) {
        Ok(h) => h,
        Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => return Ok(None),
        Err(e) => return Err(format!("the folder could not be opened (error {e})")),
    };
    let attrs = attributes(&h).ok_or("the attributes of the folder could not be read")?;
    Ok(Some(UpdatesInspect {
        is_dir: attrs & FILE_ATTRIBUTE_DIRECTORY != 0,
        reparse: attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        owner_sid: handle::owner_sid(&h).ok_or("the owner of the folder could not be read")?,
    }))
}
