//! What the system says about its look: light or dark, and whether the person asks for more contrast.

use gpui::theme::{Contrast, Scheme};
use gpui::{App, Global, WindowAppearance};

/// How the system looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Light or dark.
    pub scheme: Scheme,
    /// Whether the person asks for more contrast.
    pub contrast: Contrast,
}

/// Asks the system. Without one, in a test, only GPUI is asked, and no person's settings change what the test sees.
#[derive(Clone, Copy)]
pub(crate) struct System(pub(crate) fn(&App) -> Seen);

impl Global for System {}

/// From now on the real system is asked.
pub(crate) fn start(cx: &mut App) {
    cx.set_global(System(|cx| Seen {
        scheme: native::scheme().unwrap_or_else(|| by_gpui(cx)),
        contrast: match native::more_contrast() {
            Ok(true) => Contrast::More,
            Ok(false) => Contrast::Standard,
            Err(why) => {
                log::warn!("it is not known whether the system asks for more contrast: {why}");
                Contrast::Standard
            }
        },
    }));
}

pub(crate) fn seen(cx: &App) -> Seen {
    let gpui = |cx: &App| Seen {
        scheme: by_gpui(cx),
        contrast: Contrast::Standard,
    };
    cx.try_global::<System>().map_or_else(|| gpui(cx), |system| (system.0)(cx))
}

fn by_gpui(cx: &App) -> Scheme {
    match cx.window_appearance() {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Scheme::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Scheme::Light,
    }
}

/// For a test: the system looks like this.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend(seen: Seen, cx: &mut App) {
    struct Pretended(Seen);
    impl Global for Pretended {}
    cx.set_global(Pretended(seen));
    cx.set_global(System(|cx| cx.global::<Pretended>().0));
}

#[cfg(target_os = "macos")]
mod native {
    use gpui::theme::Scheme;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace};
    use objc2_foundation::NSArray;

    /// GPUI takes the dark look of a system with more contrast for a light one: that look has a name of its own.
    #[expect(unsafe_code, reason = "two names that AppKit gives, which never change")]
    pub(super) fn scheme() -> Option<Scheme> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
        let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let nearest = app
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]))?;
        Some(if *nearest == *dark { Scheme::Dark } else { Scheme::Light })
    }

    pub(super) fn more_contrast() -> Result<bool, String> {
        Ok(NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast())
    }
}

#[cfg(windows)]
mod native {
    use gpui::theme::Scheme;
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    pub(super) fn scheme() -> Option<Scheme> {
        None
    }

    #[expect(unsafe_code, reason = "Windows fills a value of ours, whose size it is told")]
    pub(super) fn more_contrast() -> Result<bool, String> {
        let size = size_of::<HIGHCONTRASTW>() as u32;
        let mut found = HIGHCONTRASTW {
            cbSize: size,
            ..Default::default()
        };
        let told = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, (&raw mut found).cast(), 0) };
        if told == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(found.dwFlags & HCF_HIGHCONTRASTON != 0)
    }
}

#[cfg(target_os = "linux")]
mod native {
    use gpui::theme::Scheme;

    pub(super) fn scheme() -> Option<Scheme> {
        None
    }

    /// The desktop portal knows it, and nothing in the kit asks that yet. The setting "High contrast" works.
    pub(super) fn more_contrast() -> Result<bool, String> {
        Ok(false)
    }
}
