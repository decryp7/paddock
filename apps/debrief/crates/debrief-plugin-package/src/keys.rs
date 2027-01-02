//! Publisher keys (Ed25519). A publisher signs the package digest ([`crate::digest`]) with its secret key; Debrief
//! verifies with the public key in the package's `signature` file and trusts the package when that key is one of
//! its trusted keys ([`crate::trust`]).
//!
//! Text forms (one line each, so they can be pasted into Settings or kept in a file):
//!
//! - public key: `debrief-plugin-public-key ed25519 <64 hex digits>`;
//! - secret key: `debrief-plugin-secret-key ed25519 <64 hex digits of the seed>` (keep it private);
//! - key id: the first 16 hex digits of the SHA-256 of the public key.

use crate::PackageError;
use paddock_env::{there, There};
use sha2::{Digest, Sha256};
use std::path::Path;

const PUBLIC_PREFIX: &str = "debrief-plugin-public-key ed25519 ";
const SECRET_PREFIX: &str = "debrief-plugin-secret-key ed25519 ";

/// Lowercase hexadecimal.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bytes from hexadecimal of exactly `N` bytes.
pub fn from_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// A publisher's public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    /// Reads the text form, or 64 bare hex digits.
    pub fn parse(text: &str) -> Result<PublicKey, PackageError> {
        let t = text.trim();
        let hex = t.strip_prefix(PUBLIC_PREFIX).unwrap_or(t);
        from_hex::<32>(hex).map(PublicKey).ok_or_else(|| {
            PackageError::InvalidKey("not a public key: expected \"debrief-plugin-public-key ed25519 \" and 64 hexadecimal digits".into())
        })
    }

    /// The text form.
    pub fn to_text(&self) -> String {
        format!("{PUBLIC_PREFIX}{}", to_hex(&self.0))
    }

    /// The key's id: the first 16 hex digits of the SHA-256 of the key.
    pub fn id(&self) -> String {
        to_hex(&Sha256::digest(self.0)[..8])
    }

    /// Whether `signature` is this key's signature of `message`.
    pub fn verifies(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        let key = ed25519_compact::PublicKey::new(self.0);
        key.verify(message, &ed25519_compact::Signature::new(*signature)).is_ok()
    }
}

/// A publisher's secret key (the seed of an Ed25519 key pair). Its `Debug` hides the bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey([u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretKey({})", self.public().id())
    }
}

impl SecretKey {
    /// A new random key.
    pub fn generate() -> Result<SecretKey, PackageError> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| PackageError::InvalidKey(format!("no random numbers available: {e}")))?;
        Ok(SecretKey(seed))
    }

    /// Reads the text form.
    pub fn parse(text: &str) -> Result<SecretKey, PackageError> {
        text.trim()
            .strip_prefix(SECRET_PREFIX)
            .and_then(from_hex::<32>)
            .map(SecretKey)
            .ok_or_else(|| {
                PackageError::InvalidKey(
                    "not a secret key: expected \"debrief-plugin-secret-key ed25519 \" and 64 hexadecimal digits".into(),
                )
            })
    }

    /// Makes a key and keeps it in the new file `path`, which only this user can read. A file that is there is never replaced: a lost key
    /// can't be made again.
    pub fn generate_to(path: &Path) -> Result<SecretKey, PackageError> {
        match there(path.symlink_metadata()) {
            There::No => {}
            There::Yes(_) => {
                return Err(PackageError::InvalidKey(format!(
                    "{} exists; never overwrite a key",
                    path.display()
                )))
            }
            There::NotKnown(why) => return Err(PackageError::Io(format!("cannot look at {}: {why}", path.display()))),
        }
        let key = SecretKey::generate()?;
        write_for_this_user(path, format!("{}\n", key.to_text()).as_bytes())
            .map_err(|e| PackageError::Io(format!("cannot write the key: {e}")))?;
        Ok(key)
    }

    /// The text form (keep it in a private file: [`SecretKey::generate_to`]).
    pub fn to_text(&self) -> String {
        format!("{SECRET_PREFIX}{}", to_hex(&self.0))
    }

    fn pair(&self) -> ed25519_compact::KeyPair {
        ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(self.0))
    }

    /// The matching public key.
    pub fn public(&self) -> PublicKey {
        PublicKey(*self.pair().pk)
    }

    /// The signature of `message` (deterministic).
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        *self.pair().sk.sign(message, None)
    }
}

/// Writes the new file `path`, which only this user can read. Its folder is the one that the user named and keeps its rights.
#[cfg(not(windows))]
fn write_for_this_user(path: &Path, text: &[u8]) -> Result<(), paddock_env::EnvError> {
    paddock_env::write_atomic(path, text, true)
}

/// Windows gives a new file the rights of its folder, so this one gets its own list; a folder where others can write is refused.
#[cfg(windows)]
fn write_for_this_user(path: &Path, text: &[u8]) -> Result<(), paddock_secrets::SecretsError> {
    paddock_secrets::write_owner_only(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_is_kept_for_this_user_only_and_never_replaced() {
        let d = tempfile::tempdir().unwrap();
        // The temp folder of a CI machine lets other accounts write, and a key is not kept in such a folder.
        #[cfg(windows)]
        paddock_secrets::make_folder_private(d.path()).unwrap();
        let path = d.path().join("me.key");
        let key = SecretKey::generate_to(&path).unwrap();
        assert_eq!(SecretKey::parse(&std::fs::read_to_string(&path).unwrap()).unwrap(), key);
        // It refuses a file that anyone else can read.
        #[cfg(windows)]
        assert!(paddock_secrets::read_owner_only(&path, 4096).unwrap().is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            // A link that leads nowhere stands there too.
            let link = d.path().join("link.key");
            std::os::unix::fs::symlink(d.path().join("elsewhere"), &link).unwrap();
            assert!(SecretKey::generate_to(&link).is_err());
        }
        let said = SecretKey::generate_to(&path).unwrap_err().to_string();
        assert!(said.contains("never overwrite a key"), "{said}");
        assert_eq!(SecretKey::parse(&std::fs::read_to_string(&path).unwrap()).unwrap(), key);
    }

    #[test]
    fn keys_sign_verify_and_roundtrip_through_text() {
        let sk = SecretKey::generate().unwrap();
        let pk = sk.public();
        assert_eq!(SecretKey::parse(&sk.to_text()).unwrap(), sk);
        assert_eq!(PublicKey::parse(&pk.to_text()).unwrap(), pk);
        assert_eq!(PublicKey::parse(&to_hex(&pk.0)).unwrap(), pk);
        assert_eq!(pk.id().len(), 16);
        let sig = sk.sign(b"digest");
        assert!(pk.verifies(b"digest", &sig));
        assert!(!pk.verifies(b"digest!", &sig));
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(!pk.verifies(b"digest", &bad));
        let other = SecretKey::generate().unwrap().public();
        assert!(!other.verifies(b"digest", &sig));
        assert_ne!(other.id(), pk.id());
        assert!(!format!("{sk:?}").contains(&to_hex(&sk.0)));
    }

    #[test]
    fn malformed_keys_are_refused() {
        for t in [
            "",
            "debrief-plugin-public-key ed25519 zz",
            &"a".repeat(63),
            "debrief-plugin-secret-key ed25519 00",
        ] {
            assert_eq!(PublicKey::parse(t).unwrap_err().code(), "invalidKey", "{t}");
        }
        assert!(SecretKey::parse(&to_hex(&[1u8; 32])).is_err(), "a secret key needs its prefix");
        assert_eq!(from_hex::<2>("0aff"), Some([0x0a, 0xff]));
        assert_eq!(from_hex::<2>("0afg"), None);
        assert_eq!(from_hex::<2>("é0"), None);
    }
}
