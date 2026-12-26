//! Registry reads and deletes (native glue: no decisions).

use super::wide::{from_wide, to_wide};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE,
    KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
};

/// Which root.
#[derive(Clone, Copy)]
pub enum Root {
    /// `HKEY_LOCAL_MACHINE`.
    Machine,
    /// `HKEY_USERS`.
    Users,
}

/// Which view of a 64-bit machine's registry.
#[derive(Clone, Copy)]
pub enum View {
    /// The native 64-bit view.
    Wide,
    /// The 32-bit (WOW6432Node) view.
    Narrow,
}

fn view_flag(v: View) -> u32 {
    match v {
        View::Wide => KEY_WOW64_64KEY,
        View::Narrow => KEY_WOW64_32KEY,
    }
}

/// An open key, closed on drop.
pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Opens `path` under `root` with `access` (a mask from `windows_sys`): `None` when the key is not there, `Err` when it is not known.
fn try_open(root: Root, path: &str, view: View, access: u32) -> Result<Option<Key>, u32> {
    // S1: a mapped HKLM has one view; the 32-bit one is empty (seams.rs `HKLM_MAPPED`).
    #[cfg(feature = "test-seams")]
    if matches!((root, view), (Root::Machine, View::Narrow))
        && crate::seams::HKLM_MAPPED.load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(None);
    }
    let root = match root {
        Root::Machine => HKEY_LOCAL_MACHINE,
        Root::Users => HKEY_USERS,
    };
    let wide = to_wide(path);
    let mut out: HKEY = std::ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated and `out` is a valid out pointer.
    let rc = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, access | view_flag(view), &mut out) };
    match rc {
        ERROR_SUCCESS => Ok(Some(Key(out))),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        e => Err(e),
    }
}

/// The key at `path` for reading, `None` when there is none; `Err` when that is not known.
pub fn look(root: Root, path: &str, view: View) -> Result<Option<Key>, String> {
    try_open(root, path, view, KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)
        .map_err(|e| format!("a registry key could not be opened (error {e})"))
}

/// The names of the account hives that are loaded.
pub fn user_hives() -> Result<Vec<String>, String> {
    look(Root::Users, "", View::Wide)?
        .ok_or("the registry has no account hives")?
        .subkeys()
}

/// Opens a key that the caller cannot go on without: a key that is missing and one that cannot be opened end alike.
fn open(root: Root, path: &str, view: View, access: u32) -> Option<Key> {
    // conformance: dropped-error — every caller refuses, or counts a failure, without the key
    try_open(root, path, view, access).ok().flatten()
}

/// Opens for reading.
pub fn open_read(root: Root, path: &str, view: View) -> Option<Key> {
    open(root, path, view, KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)
}

/// Opens for deleting values.
pub fn open_write(root: Root, path: &str, view: View) -> Option<Key> {
    open(
        root,
        path,
        view,
        KEY_SET_VALUE | KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS,
    )
}

impl Key {
    /// The names of the subkeys (at most 4096).
    pub fn subkeys(&self) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        for index in 0..4096u32 {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            // SAFETY: `buf` and `len` describe the same buffer.
            let rc = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match rc {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break,
                e => return Err(format!("the registry keys could not be listed (error {e})")),
            }
            names.push(from_wide(&buf[..len as usize]));
        }
        Ok(names)
    }

    /// A string value (`REG_SZ` or `REG_EXPAND_SZ`, not expanded); `None` when there is none of that kind (or an absurdly long one).
    pub fn string(&self, name: &str) -> Result<Option<String>, String> {
        let failed = |e: u32| format!("a registry value could not be read (error {e})");
        let wide = to_wide(name);
        let mut kind = 0u32;
        let mut size = 0u32;
        // SAFETY: a size query with a null data pointer.
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        match rc {
            ERROR_SUCCESS => {}
            ERROR_FILE_NOT_FOUND => return Ok(None),
            e => return Err(failed(e)),
        }
        if !(kind == REG_SZ || kind == REG_EXPAND_SZ) || size > 64 * 1024 {
            return Ok(None);
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut size2 = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `size2` bytes.
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size2,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(failed(rc));
        }
        Ok(Some(from_wide(&buf)))
    }

    /// Every string value as (name, data), at most 1024.
    pub fn string_values(&self) -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        for index in 0..1024u32 {
            let mut name = [0u16; 16384];
            let mut name_len = name.len() as u32;
            let mut kind = 0u32;
            let mut data = vec![0u16; 16384];
            let mut data_len = (data.len() * 2) as u32;
            // SAFETY: the buffers and their lengths agree.
            let rc = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr().cast(),
                    &mut data_len,
                )
            };
            match rc {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break,
                // Longer than any path: it cannot name a program of ours.
                ERROR_MORE_DATA => continue,
                e => {
                    return Err(format!(
                        "the registry values could not be listed (error {e})"
                    ));
                }
            }
            if kind == REG_SZ || kind == REG_EXPAND_SZ {
                let text = from_wide(&data);
                // A REG_EXPAND_SZ command (`%ProgramFiles%\\App\\app.exe`) is compared as Windows would run it.
                let text = if kind == REG_EXPAND_SZ {
                    expand(&text)
                } else {
                    text
                };
                out.push((from_wide(&name[..name_len as usize]), text));
            }
        }
        Ok(out)
    }

    /// Deletes a value; `true` when it is gone.
    #[must_use = "false means the value is still in the registry"]
    pub fn delete_value(&self, name: &str) -> bool {
        let wide = to_wide(name);
        // SAFETY: NUL-terminated name.
        unsafe { RegDeleteValueW(self.0, wide.as_ptr()) == ERROR_SUCCESS }
    }
}

/// `ExpandEnvironmentStringsW` (the text unchanged when it cannot be expanded).
fn expand(text: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let wide = to_wide(text);
    let mut buf = vec![0u16; 4096];
    // SAFETY: NUL-terminated input and a buffer of the stated length.
    let n = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
        as usize;
    if n == 0 || n > buf.len() {
        text.to_string()
    } else {
        from_wide(&buf[..n])
    }
}
