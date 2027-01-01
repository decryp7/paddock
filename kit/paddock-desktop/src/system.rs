//! What the system says about its look: light or dark, and whether the person asks for more contrast.

use gpui::theme::{Accent, Contrast, Look, Scheme};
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
pub struct System {
    seen: fn(&App) -> Seen,
    /// Begins to listen where the system tells of a change by itself.
    follow: fn(&App),
    /// Connects the browser. A test has none.
    browser: fn(&mut App),
}

impl Global for System {}

impl System {
    /// How a window looks before the program knows the person's settings.
    pub(crate) fn look(&self, accent: Accent, cx: &App) -> Look {
        let Seen { scheme, contrast } = (self.seen)(cx);
        Look {
            scheme,
            contrast,
            ..Look::new(accent)
        }
    }
}

/// The real system.
pub fn real() -> System {
    let seen = |cx: &App| Seen {
        scheme: native::scheme().unwrap_or_else(|| by_gpui(cx)),
        contrast: match native::more_contrast(cx) {
            Ok(true) => Contrast::More,
            Ok(false) => Contrast::Standard,
            Err(why) => {
                log::warn!("it is not known whether the system asks for more contrast: {why}");
                Contrast::Standard
            }
        },
    };
    System {
        seen,
        #[cfg(target_os = "linux")]
        follow: native::follow,
        #[cfg(not(target_os = "linux"))]
        follow: |_| (),
        browser: crate::browser::connect,
    }
}

/// From now on this one is asked.
pub(crate) fn start(system: System, cx: &mut App) {
    cx.set_global(system);
    (system.follow)(cx);
    (system.browser)(cx);
}

pub(crate) fn seen(cx: &App) -> Seen {
    let gpui = |cx: &App| Seen {
        scheme: by_gpui(cx),
        contrast: Contrast::Standard,
    };
    cx.try_global::<System>().map_or_else(|| gpui(cx), |system| (system.seen)(cx))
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
    start(pretended(seen, cx), cx);
}

/// For a test: a system that looks like this.
#[cfg(any(test, feature = "test-support"))]
pub fn pretended(seen: Seen, cx: &mut App) -> System {
    struct Pretended(Seen);
    impl Global for Pretended {}
    cx.set_global(Pretended(seen));
    System {
        seen: |cx| cx.global::<Pretended>().0,
        follow: |_| (),
        browser: |_| (),
    }
}

#[cfg(target_os = "macos")]
mod native {
    use gpui::App;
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

    pub(super) fn more_contrast(_: &App) -> Result<bool, String> {
        Ok(NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast())
    }
}

#[cfg(windows)]
mod native {
    use gpui::App;
    use gpui::theme::Scheme;
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    pub(super) fn scheme() -> Option<Scheme> {
        None
    }

    #[expect(unsafe_code, reason = "Windows fills a value of ours, whose size it is told")]
    pub(super) fn more_contrast(_: &App) -> Result<bool, String> {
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
    use ashpd::desktop::settings::{Contrast, Settings};
    use futures::StreamExt;
    use gpui::theme::Scheme;
    use gpui::{App, AsyncApp, Global};

    /// What the desktop's portal said last.
    struct Told(Contrast);

    impl Global for Told {}

    pub(super) fn scheme() -> Option<Scheme> {
        None
    }

    /// Until the portal has answered, and without one, nobody asks for more.
    pub(super) fn more_contrast(cx: &App) -> Result<bool, String> {
        Ok(cx.try_global::<Told>().is_some_and(|told| told.0 == Contrast::High))
    }

    /// Hears the desktop's portal. No window waits for it: they change when it answers.
    pub(super) fn follow(cx: &App) {
        cx.spawn(async move |cx| {
            if let Err(why) = hear(cx).await {
                log::info!("the desktop doesn't say whether the person wants more contrast; the program's own setting decides: {why}");
            }
        })
        .detach();
    }

    async fn hear(cx: &mut AsyncApp) -> ashpd::Result<()> {
        let portal = Settings::new().await?;
        // Listening comes first, so that no change is lost in between.
        let mut changes = std::pin::pin!(portal.receive_contrast_changed().await?);
        let mut now = Some(portal.contrast().await?);
        while let Some(contrast) = now {
            cx.update(|cx| {
                cx.set_global(Told(contrast));
                crate::settings::follow_appearance(cx);
            });
            now = changes.next().await;
        }
        Ok(())
    }
}
