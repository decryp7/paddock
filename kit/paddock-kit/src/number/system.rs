//! What the system answers when it is asked for its formats.

use icu_locale_core::Locale;

/// The names of the regions, as the system writes them; `None` when it names none.
#[derive(Debug)]
pub(super) struct Formats {
    pub(super) numbers: Option<String>,
    pub(super) dates: Option<String>,
}

/// The name that ICU reads, out of `de-DE` (Windows), `en_US@rg=dezzzz` (macOS) or `de_DE.UTF-8@euro` (Linux). `C` and `POSIX` are no region.
pub(super) fn name(system: &str) -> Option<String> {
    let (base, more) = system.split_once('@').unwrap_or((system, ""));
    let base = base.split('.').next().unwrap_or(base).replace('_', "-");
    if matches!(base.as_str(), "" | "C" | "POSIX") {
        return None;
    }
    // macOS: the language of one region with the formats of another, "dezzzz" for Germany. ICU passes over it, so it becomes the region.
    let other = more.split(';').find_map(|part| part.strip_prefix("rg=")?.strip_suffix("zzzz"));
    let Some(region) = other.and_then(|r| r.parse().ok()) else {
        return Some(base);
    };
    let mut locale: Locale = base.parse().ok()?;
    locale.id.region = Some(region);
    Some(locale.to_string())
}

/// Linux: `LC_ALL`, else the setting for the matter itself, else `LANG`. An empty one counts as missing.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn posix(variable: impl Fn(&str) -> Option<String>) -> Formats {
    let set = |name: &str| variable(name).filter(|v| !v.is_empty());
    let of = |matter| set("LC_ALL").or_else(|| set(matter)).or_else(|| set("LANG"));
    Formats {
        numbers: of("LC_NUMERIC"),
        dates: of("LC_TIME"),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn formats() -> Formats {
    // conformance: dropped-error — a value that is no Unicode names no region
    posix(|name| std::env::var(name).ok())
}

#[cfg(target_os = "macos")]
pub(super) fn formats() -> Formats {
    let region = objc2_foundation::NSLocale::currentLocale().localeIdentifier().to_string();
    one(Some(region))
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "the buffer lives through the call, and its length goes along")]
pub(super) fn formats() -> Formats {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    // LOCALE_NAME_MAX_LENGTH.
    let mut name = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    // The length counts the zero at the end; 0 is a failure.
    let length = usize::try_from(length).unwrap_or(0).checked_sub(1);
    one(length.map(|n| String::from_utf16_lossy(&name[..n])))
}

/// macOS and Windows have one region for both.
#[cfg(any(target_os = "macos", windows))]
fn one(region: Option<String>) -> Formats {
    Formats {
        numbers: region.clone(),
        dates: region,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_asks_in_the_order_of_posix() {
        let of = |set: &[(&str, &str)]| {
            let f = posix(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()));
            [f.numbers, f.dates].map(|n| n.unwrap_or_default())
        };
        let (lang, time, number) = (("LANG", "en_US"), ("LC_TIME", "en_GB"), ("LC_NUMERIC", "de_DE"));
        assert_eq!(of(&[lang, time, number]), ["de_DE", "en_GB"]);
        assert_eq!(of(&[lang, time]), ["en_US", "en_GB"]);
        assert_eq!(of(&[lang, time, number, ("LC_ALL", "fr_FR")]), ["fr_FR", "fr_FR"]);
        assert_eq!(of(&[lang, ("LC_ALL", ""), ("LC_TIME", "")]), ["en_US", "en_US"]);
        assert_eq!(of(&[]), ["", ""]);
    }

    #[test]
    fn this_system_answers() {
        // Whatever it is: that the call itself works. A Linux machine may have none of the settings.
        let formats = formats();
        assert!(cfg!(target_os = "linux") || formats.dates.is_some_and(|n| n.len() > 1));
    }
}
