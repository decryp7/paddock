//! Whether Pitcrew can update itself: only a build with the public key of its updates can (CI secret `TAURI_UPDATER_PUBKEY`, read with
//! `option_env!`; the updates are signed with minisign). A build without a key says "Updates are not available in this build". The check
//! and the install come with the GPUI version, through the shared updater, and only when the user asks.

use crate::dto::AppUpdateStatusDto;

/// The update public key given to this build.
const BUILD_PUBKEY: Option<&str> = option_env!("TAURI_UPDATER_PUBKEY");

/// The key to verify updates with: the build's, else the configured one; `None` when neither looks like a
/// Tauri updater public key (base64 of a minisign public key file).
pub fn resolve_pubkey(build: Option<&str>, config: Option<&str>) -> Option<String> {
    let pick = |k: Option<&str>| k.map(str::trim).filter(|k| !k.is_empty()).map(str::to_string);
    let key = pick(build).or_else(|| pick(config))?;
    looks_like_public_key(&key).then_some(key)
}

/// A minisign public key file is two lines (~ 100 bytes); Tauri stores it base64-encoded. This is a sanity check
/// against pasting the wrong secret (e.g. the private key, which is much longer); the check of a signature verifies for real.
fn looks_like_public_key(key: &str) -> bool {
    (80..=400).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

/// Whether this build, of `version`, can update itself.
pub fn status(version: &str) -> AppUpdateStatusDto {
    status_for(resolve_pubkey(BUILD_PUBKEY, None).is_some(), version.to_string())
}

fn status_for(has_key: bool, version: String) -> AppUpdateStatusDto {
    if has_key {
        AppUpdateStatusDto {
            available: true,
            reason: None,
            current_version: version,
        }
    } else {
        AppUpdateStatusDto {
            available: false,
            reason: Some("Updates are not available in this build.".into()),
            current_version: version,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The shape of a Tauri updater public key (base64 of "untrusted comment: …\nRW…"), not a real key.
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDAwMDAwMDAwMDAwMDAwMDAKUldRQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE=";

    #[test]
    fn the_build_key_wins_and_junk_is_refused() {
        assert_eq!(resolve_pubkey(Some(KEY), Some("other")).as_deref(), Some(KEY));
        assert_eq!(resolve_pubkey(Some("  "), Some(KEY)).as_deref(), Some(KEY));
        assert_eq!(resolve_pubkey(None, Some("")), None);
        assert_eq!(resolve_pubkey(Some("not a key!"), None), None);
        assert_eq!(resolve_pubkey(Some(&"A".repeat(2000)), None), None, "a private key is far longer");
    }

    #[test]
    fn a_build_without_a_key_says_so() {
        let s = status_for(false, "0.1.0".into());
        assert!(!s.available);
        assert_eq!(s.reason.as_deref(), Some("Updates are not available in this build."));
        assert!(status_for(true, "0.1.0".into()).available);
        if BUILD_PUBKEY.is_none() {
            assert_eq!(status("0.1.0"), s);
        }
    }
}
