//! `self-test`: what the ADR 0039 artifact gate reads from a built `paddock-setup.exe` (the app's identifier, product, main
//! binary and the update key's fingerprint) so a release gate can compare them with the app's configuration.

use base64::Engine;

/// The include's version string, bumped when the installer include's contract changes (the gate also checks the include).
pub const SETUP_VERSION: &str = "1";

/// The minisign key id (16 uppercase hex digits, as `minisign -V` shows it) of Tauri's base64 public key text, `None` when
/// the text is not a minisign public key.
pub fn key_fingerprint(key_text: &str) -> Option<String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    // conformance: dropped-error — the text is no key, which is what `None` says; the release gate then stops
    let outer = b64.decode(key_text.trim()).ok()?;
    let outer = String::from_utf8(outer).ok()?;
    let inner = outer.lines().nth(1)?;
    // conformance: dropped-error — as above
    let raw = b64.decode(inner.trim()).ok()?;
    if raw.len() < 10 || &raw[..2] != b"Ed" {
        return None;
    }
    Some(
        raw[2..10]
            .iter()
            .rev()
            .map(|b| format!("{b:02X}"))
            .collect(),
    )
}

/// What the line about the app's id begins with.
pub const IDENTIFIER: &str = "identifier=";
/// What the line about the update key begins with, in every self-test: `key_fingerprint=`, then 16 hex digits, or `none`.
pub const KEY: &str = "key_fingerprint=";
/// What the line about the address begins with where an app looks for updates.
pub const ADDRESS: &str = "update_address=";
/// What stands there when a build has none.
pub const NONE: &str = "none";

/// Where an app's updates come from: the app's id as `bundle.toml` has it, under which its installer says that it runs, the key that the
/// updates are signed with, and the address of the list of the newest version. They are one value, because an app that lacks one of them
/// never updates itself, or does so while its installer runs.
#[derive(Debug, Clone, Copy)]
pub struct Published {
    identifier: &'static str,
    key: &'static str,
    address: &'static str,
}

impl Published {
    /// `key` is the public one that the build was given, `option_env!("...")`. A build without a key has no updates.
    pub const fn new(
        identifier: &'static str,
        key: Option<&'static str>,
        address: &'static str,
    ) -> Option<Published> {
        match key {
            Some(key) if !key.is_empty() => Some(Published {
                identifier,
                key,
                address,
            }),
            _ => None,
        }
    }

    /// The app's id.
    pub const fn identifier(&self) -> &'static str {
        self.identifier
    }

    /// The public key.
    pub const fn key(&self) -> &'static str {
        self.key
    }

    /// The address of the list.
    pub const fn address(&self) -> &'static str {
        self.address
    }
}

/// The lines about updates that an app prints in its `--self-test`.
///
/// # Errors
/// There is a key and it can't be read, and why.
pub fn of_app(updates: Option<Published>) -> Result<String, String> {
    let key = key_line(updates.map(|from| from.key))?;
    let (id, address) = updates.map_or((NONE, NONE), |from| (from.identifier, from.address));
    Ok(format!("{IDENTIFIER}{id}\n{key}\n{ADDRESS}{address}\n"))
}

/// The line that says which update key a program was built with.
fn key_line(key: Option<&str>) -> Result<String, String> {
    let Some(text) = key.filter(|text| !text.trim().is_empty()) else {
        return Ok(format!("{KEY}{NONE}"));
    };
    paddock_updater::UpdateKey::parse(text)?;
    let id = key_fingerprint(text).ok_or("the update public key has no id")?;
    Ok(format!("{KEY}{id}"))
}

/// The lines `self-test` prints: `name=value`, one per line.
/// `stop_all` says whether this build can stop other sessions' programs (`paddock_proc::installed` was in the tree): the
/// release gate must require `stop_all=present`, because `absent` makes `stop-all` fail at install time. `seams` says whether the test seams (cargo
/// feature `test-seams`, user decision 313) are compiled in; the release gate requires `seams=absent`.
pub fn report(b: &crate::Baked, stop_all: bool, seams: bool) -> Vec<String> {
    let or_none = |v: Option<&str>| v.unwrap_or("none").to_string();
    // `invalid` says it, and whoever reads the report refuses it.
    let key = key_line(b.update_key).unwrap_or_else(|_| format!("{KEY}invalid"));
    vec![
        format!("setup_version={SETUP_VERSION}"),
        format!("{IDENTIFIER}{}", or_none(b.identifier)),
        format!("product={}", or_none(b.product)),
        format!("main={}", or_none(b.main)),
        format!(
            "update_key={}",
            if b.update_key.is_some() {
                "present"
            } else {
                "none"
            }
        ),
        key,
        format!("stop_all={}", if stop_all { "present" } else { "absent" }),
        format!("seams={}", if seams { "present" } else { "absent" }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: [u8; 8]) -> String {
        let mut raw = vec![b'E', b'd'];
        raw.extend(id);
        raw.extend([7u8; 32]);
        let inner = base64::engine::general_purpose::STANDARD.encode(raw);
        base64::engine::general_purpose::STANDARD.encode(format!(
            "untrusted comment: minisign public key: X\n{inner}\n"
        ))
    }

    #[test]
    fn fingerprint_is_the_key_id_most_significant_byte_first() {
        assert_eq!(
            key_fingerprint(&key([0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF])).as_deref(),
            Some("EFCDAB8967452301")
        );
    }

    #[test]
    fn not_a_key_has_no_fingerprint() {
        assert_eq!(key_fingerprint(""), None);
        assert_eq!(key_fingerprint("!!!"), None);
        assert_eq!(
            key_fingerprint(&base64::engine::general_purpose::STANDARD.encode("only one line")),
            None
        );
        let short = base64::engine::general_purpose::STANDARD.encode("c\nQUJD\n");
        assert_eq!(key_fingerprint(&short), None);
    }

    #[test]
    fn report_names_everything_baked_in() {
        let b = crate::Baked {
            identifier: Some("com.decryp7.dyno"),
            product: Some("Dyno"),
            main: Some("dyno.exe"),
            update_key: None,
        };
        assert_eq!(
            report(&b, false, false),
            [
                "setup_version=1",
                "identifier=com.decryp7.dyno",
                "product=Dyno",
                "main=dyno.exe",
                "update_key=none",
                "key_fingerprint=none",
                "stop_all=absent",
                "seams=absent"
            ]
        );
        let k: &'static str = Box::leak(key([1, 2, 3, 4, 5, 6, 7, 8]).into_boxed_str());
        let b2 = crate::Baked {
            update_key: Some(k),
            ..b
        };
        let r = report(&b2, true, true);
        assert_eq!(r[4], "update_key=present");
        assert_eq!(r[5], "key_fingerprint=0807060504030201");
        assert_eq!(r[6], "stop_all=present");
        assert_eq!(
            r[7], "seams=present",
            "a build with the test seams says so: the release gate refuses it"
        );
        let b3 = crate::Baked {
            identifier: None,
            product: None,
            main: None,
            update_key: Some("garbage"),
        };
        let r3 = report(&b3, false, false);
        assert_eq!(&r3[1..4], ["identifier=none", "product=none", "main=none"]);
        assert_eq!(r3[5], "key_fingerprint=invalid");
    }

    #[test]
    fn a_key_that_can_not_be_read_is_never_none() {
        for nothing in [None, Some(""), Some(" \n")] {
            assert_eq!(key_line(nothing).as_deref(), Ok("key_fingerprint=none"));
        }
        let good = key([1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            key_line(Some(&good)).as_deref(),
            Ok("key_fingerprint=0807060504030201")
        );
        for damaged in ["garbage", &good[..good.len() / 2]] {
            assert!(key_line(Some(damaged)).is_err(), "{damaged}");
        }
    }

    #[test]
    fn an_app_says_everything_about_its_updates_or_that_it_has_none() {
        let from = |key| Published::new("net.example.app", key, "https://a.test/latest.json");
        let none = "identifier=none\nkey_fingerprint=none\nupdate_address=none\n";
        for without in [None, Some("")] {
            assert_eq!(of_app(from(without)).as_deref(), Ok(none));
        }
        let good: &'static str = Box::leak(key([1, 2, 3, 4, 5, 6, 7, 8]).into_boxed_str());
        assert_eq!(
            of_app(from(Some(good))).as_deref(),
            Ok(
                "identifier=net.example.app\nkey_fingerprint=0807060504030201\nupdate_address=https://a.test/latest.json\n"
            )
        );
        assert!(of_app(from(Some("garbage"))).is_err());
    }
}
