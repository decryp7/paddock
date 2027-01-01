//! What Windows draws by itself around and behind a window, taken off. The popover is higher than what is seen of it, and Windows would draw
//! around the whole.

use gpui::Result;
use windows_sys::Win32::Foundation::{E_INVALIDARG, HWND};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};

/// Call it while the window is made, before it is drawn for the first time. Later, turning the frame off is not reliable
/// (<https://github.com/zed-industries/gpui/issues/172>).
pub(super) fn take_off(window: HWND) {
    // The frame, with its shadow.
    told("the frame", set(window, DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED));
    // The material that GPUI asked for (`super::CLEAR`).
    told("the material behind it", set(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE));
    told("the round corners", set(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND));
}

fn told(what: &str, done: Result<Done>) {
    match done {
        Ok(Done::Set) => {}
        Ok(Done::NotKnownHere) => log::debug!("the popover: this Windows has no setting for {what}"),
        Err(why) => log::warn!("the popover: Windows keeps {what}: {why}"),
    }
}

#[derive(Debug, PartialEq)]
enum Done {
    Set,
    /// Windows before 11 has neither round corners nor that material, and answers so to a setting that it doesn't know.
    NotKnownHere,
}

#[expect(unsafe_code, reason = "a plain call, and what it reads outlives it")]
fn set(window: HWND, setting: i32, value: i32) -> Result<Done> {
    let size = size_of_val(&value) as u32;
    match unsafe { DwmSetWindowAttribute(window, setting as u32, (&raw const value).cast(), size) } {
        0 => Ok(Done::Set),
        E_INVALIDARG => Ok(Done::NotKnownHere),
        why => Err(std::io::Error::from_raw_os_error(why).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Dwm::{DWMSBT_MAINWINDOW, DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW};

    /// A window as GPUI makes a popover, with the system's own class. It is never shown.
    struct Hidden(HWND);

    impl Hidden {
        #[expect(unsafe_code, reason = "a plain call, and the texts outlive it")]
        fn new() -> Self {
            let class: Vec<u16> = "Static\0".encode_utf16().collect();
            let none = std::ptr::null_mut();
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    300,
                    700,
                    none,
                    none,
                    none,
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
            Self(window)
        }

        #[expect(unsafe_code, reason = "a plain call, and what it writes outlives it")]
        fn get(&self, setting: i32) -> Result<i32, i32> {
            let mut value = -1_i32;
            let size = size_of_val(&value) as u32;
            match unsafe { DwmGetWindowAttribute(self.0, setting as u32, (&raw mut value).cast(), size) } {
                0 => Ok(value),
                why => Err(why),
            }
        }
    }

    impl Drop for Hidden {
        #[expect(unsafe_code, reason = "this test made the window, on this thread")]
        fn drop(&mut self) {
            let gone = unsafe { DestroyWindow(self.0) } != 0;
            assert!(gone || std::thread::panicking(), "{}", std::io::Error::last_os_error());
        }
    }

    #[test]
    fn windows_draws_neither_a_frame_nor_a_material() {
        let window = Hidden::new();
        let look = || [DWMWA_NCRENDERING_ENABLED, DWMWA_SYSTEMBACKDROP_TYPE].map(|setting| window.get(setting));
        // As GPUI leaves it.
        let asked = set(window.0, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW);
        let before = look();
        take_off(window.0);
        let after = look();
        if before[0] != Ok(1) {
            paddock_testkit::not_measured!(
                &format!("Windows doesn't say that it draws the frame of a window that nobody sees: {before:?}"),
                "look at the popover on Windows 11"
            );
        }
        assert_eq!(after[0], Ok(0), "the frame");
        if before[1] != Ok(DWMSBT_MAINWINDOW) {
            paddock_testkit::not_measured!(
                &format!("this Windows doesn't say which material a window has: {asked:?}, {before:?}"),
                "look at the popover on Windows 11"
            );
        }
        assert_eq!(after[1], Ok(DWMSBT_NONE), "the material");
    }

    #[test]
    fn a_window_that_is_not_there_is_a_failure() {
        assert!(set(std::ptr::null_mut(), DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED).is_err());
    }
}
