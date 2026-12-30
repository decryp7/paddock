//! What Windows is told about an icon that it knows by a number (`guidItem`). `tray-icon` 0.28.0 leaves the number out where it changes the text,
//! and Windows then finds no icon; and it doesn't take the icon of a crashed run away. Both calls name the icon by its number alone, as
//! Microsoft's sample "NotificationIcon" does (`DeleteNotificationIcon`, `RestoreTooltip`).

use gpui::Result;
use windows_sys::Win32::UI::Shell::{NIF_GUID, NIF_TIP, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_MESSAGE, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows_sys::core::GUID;

/// Takes away the icon with this number that an earlier run left. Mostly there is none, so a refusal means nothing.
pub(super) fn take_away(number: u128) {
    if tell(NIM_DELETE, &named(number)) {
        log::info!("an earlier run left a tray icon; it is taken away");
    }
}

/// Changes the text under the pointer.
pub(super) fn say(number: u128, text: &str) -> Result<()> {
    if tell(NIM_MODIFY, &with_text(number, text)) {
        return Ok(());
    }
    // Windows gives a reason only sometimes.
    let reason = std::io::Error::last_os_error();
    anyhow::bail!("Windows didn't take the new text of a tray icon: {reason}")
}

#[expect(unsafe_code, reason = "a plain call, and what it reads outlives it")]
fn tell(message: NOTIFY_ICON_MESSAGE, icon: &NOTIFYICONDATAW) -> bool {
    unsafe { Shell_NotifyIconW(message, icon) != 0 }
}

fn named(number: u128) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        uFlags: NIF_GUID,
        guidItem: GUID::from_u128(number),
        ..Default::default()
    }
}

fn with_text(number: u128, text: &str) -> NOTIFYICONDATAW {
    let mut icon = named(number);
    icon.uFlags |= NIF_TIP;
    // The last unit stays zero: that ends the text.
    let room = icon.szTip.len() - 1;
    for (unit, to) in text.encode_utf16().take(room).zip(&mut icon.szTip) {
        *to = unit;
    }
    icon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_text_names_the_icon_by_its_number() {
        let icon = with_text(0x1234_5678_0000_0000_0000_0000_0000_0009, "CPU 40 %");
        assert_eq!(icon.uFlags, NIF_GUID | NIF_TIP);
        assert_eq!((icon.guidItem.data1, icon.guidItem.data4[7]), (0x1234_5678, 9));
        let text: Vec<u16> = "CPU 40 %".encode_utf16().chain([0]).collect();
        assert_eq!(icon.szTip[..9], text);
        assert_eq!(icon.cbSize as usize, size_of::<NOTIFYICONDATAW>());
    }

    #[test]
    fn a_long_text_keeps_the_zero_at_its_end() {
        let icon = with_text(1, &"x".repeat(300));
        assert_eq!(icon.szTip[126..], [u16::from(b'x'), 0]);
    }

    #[test]
    fn an_icon_is_taken_away_by_its_number_alone() {
        let icon = named(7);
        assert_eq!((icon.uFlags, icon.guidItem.data4[7]), (NIF_GUID, 7));
        assert!(icon.hWnd.is_null());
    }
}
