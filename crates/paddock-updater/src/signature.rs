//! The minisign signature check of a downloaded update, against the public key built into the app (Tauri's updater key
//! format: the base64 of the `.pub` file `tauri signer generate` writes).
//!
//! - Only pre-hashed signatures (`ED`, what `tauri signer sign` makes) are accepted, so the file is checked as a stream in
//!   bounded memory; a legacy signature is refused.
//! - The signed version is required: the trusted comment (covered by the global signature) must carry `version:<v>` equal
//!   to the version the release information announced. Without it a tampered `latest.json` could pair a newer version
//!   number with an older, validly signed package (GHSA-j38x-g3m3-95fr; Tauri's `requireSignedVersion`).
//! - The signed product is required too: the family's apps share one key, so the trusted comment's `file:<name>` must be a package of this
//!   [`Product`]. Without it release information that names another app's validly signed package would replace this app by that one.
//! - The check reads the file once, in [`CHUNK`]-byte pieces, reporting progress and looking at the job's cancel token
//!   between pieces. (minisign hashes with BLAKE2b, which the downloader does not compute while writing; this read is the
//!   one exception to "never re-read a just-downloaded file", and it is what the installer is then handed.)

use crate::error::UpdateError;
use crate::rules::{Misfit, signed_for};
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use paddock_jobs::JobContext;
use std::path::Path;

/// Bytes read per step of the check.
pub const CHUNK: usize = 1 << 20;
/// A public key or signature text longer than this is not one.
const MAX_TEXT: usize = 8192;

/// The app's update public key, parsed once.
#[derive(Clone)]
pub struct UpdateKey(PublicKey);

impl std::fmt::Debug for UpdateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UpdateKey(..)")
    }
}

impl UpdateKey {
    /// Parses Tauri's key format: base64 of `untrusted comment: ...\n<base64 key>\n`.
    pub fn parse(text: &str) -> Result<UpdateKey, String> {
        let file = decode_text(text, "the update public key")?;
        PublicKey::decode(&file)
            .map(UpdateKey)
            .map_err(|e| format!("the update public key is not a minisign public key ({e})"))
    }

    /// The build's key from the first non-empty of `candidates` (the build-time one, then the configured one). `None` when there is none:
    /// this build has no updates.
    ///
    /// # Errors
    /// The key is damaged, and why. No other candidate is tried, and this build has no updates either.
    pub fn resolve<'a>(
        candidates: impl IntoIterator<Item = Option<&'a str>>,
    ) -> Result<Option<UpdateKey>, String> {
        candidates
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|k| !k.is_empty())
            .map(UpdateKey::parse)
            .transpose()
    }
}

/// The name of an app as its packages carry it (`Dyno` in `Dyno_1.1.0_x64-setup.exe`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product(String);

impl Product {
    /// # Errors
    /// The name is empty or can't stand in a file name.
    pub fn new(name: &str) -> Result<Product, String> {
        if name.trim().is_empty()
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(format!(
                "`{}` is not the name of an app's packages",
                name.escape_debug().take(60).collect::<String>()
            ));
        }
        Ok(Product(name.to_string()))
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the update key has signed: the package's file name and version. Only [`verify`] makes one, so nobody judges a text that wasn't checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    file: String,
    version: semver::Version,
}

impl Signed {
    /// Reads the trusted comment of a signature: `timestamp:1\tfile:Dyno_1.2.3_amd64.deb\tversion:1.2.3`.
    fn read(trusted_comment: &str) -> Result<Signed, String> {
        let field = |name: &str| {
            trusted_comment
                .split('\t')
                .find_map(|field| field.strip_prefix(name))
        };
        let version =
            field("version:").ok_or("the signature does not name the version it was made for")?;
        let version =
            semver::Version::parse(version.trim().trim_start_matches('v')).map_err(|_| {
                format!(
                    "the signature was made for version {}, which is not a version",
                    version.chars().take(40).collect::<String>()
                )
            })?;
        let file =
            field("file:").ok_or("the signature does not name the package it was made for")?;
        Ok(Signed {
            file: file.into(),
            version,
        })
    }

    /// As [`verify`] would give it back for this trusted comment, for tests of what comes after the check.
    ///
    /// # Errors
    /// The version or the file's name is missing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pretend(trusted_comment: &str) -> Result<Signed, String> {
        Signed::read(trusted_comment)
    }

    /// The name of the file that was signed.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The version that it was signed as.
    pub fn version(&self) -> &semver::Version {
        &self.version
    }
}

/// Checks what `package` gives to read against `signature` (base64 of a minisign signature file). Whoever goes on to use the package has to
/// read it from the same open file: a path may lead to something else by then.
/// With `ctx`, the bytes read are added to its current phase and a cancel stops the check.
///
/// # Errors
/// The signature isn't one of `key` for these bytes, or they could not be read.
pub fn verify(
    key: &UpdateKey,
    package: impl std::io::Read,
    signature: &str,
    ctx: Option<&JobContext>,
) -> Result<Signed, VerifyError> {
    let invalid = |detail: String| VerifyError::Invalid(UpdateError::SignatureInvalid { detail });
    let text = decode_text(signature, "the signature").map_err(invalid)?;
    let sig = Signature::decode(&text)
        .map_err(|e| invalid(format!("the signature cannot be read ({e})")))?;
    // `verify_stream` refuses only another key and a legacy signature.
    let mut verifier = key.0.verify_stream(&sig).map_err(|e| {
        invalid(match e {
            minisign_verify::Error::UnexpectedKeyId => {
                "the update was signed with another key than this app's".to_string()
            }
            _ => "legacy (not pre-hashed) signatures are not accepted".to_string(),
        })
    })?;
    let mut feed = Feed {
        verifier: &mut verifier,
        ctx,
    };
    let copied = std::io::copy(
        &mut std::io::BufReader::with_capacity(CHUNK, package),
        &mut feed,
    )
    .and_then(|_| std::io::Write::flush(&mut feed));
    if let Err(e) = copied {
        let cancelled = ctx.is_some_and(|c| c.check().is_err());
        return Err(if cancelled {
            VerifyError::Cancelled
        } else {
            VerifyError::Io(e.to_string())
        });
    }
    verifier
        .finalize()
        .map_err(|_| invalid("the file does not match its signature".into()))?;
    // Only now is the trusted comment trustworthy: the global signature checked above covers it.
    Signed::read(sig.trusted_comment()).map_err(invalid)
}

/// [`verify`] for the file at this path, which also has to be signed as a package of `product` in the version `announced`.
///
/// # Errors
/// As [`verify`], or it is a package of another version or another app.
pub fn verify_file(
    key: &UpdateKey,
    file: &Path,
    signature: &str,
    product: &Product,
    announced: &semver::Version,
    ctx: Option<&JobContext>,
) -> Result<Signed, VerifyError> {
    let opened = std::fs::File::open(file).map_err(|e| VerifyError::Io(e.to_string()))?;
    let signed = verify(key, opened, signature, ctx)?;
    match signed_for(&signed, product, announced) {
        Ok(_) => Ok(signed),
        Err(wrong @ Misfit::OtherVersion { .. }) => {
            Err(VerifyError::Invalid(UpdateError::SignatureInvalid {
                detail: wrong.to_string(),
            }))
        }
        Err(wrong) => Err(VerifyError::OtherProduct(wrong.to_string())),
    }
}

/// Checks `bytes` against `signature` (base64 of a minisign signature file) with the key, and returns the signed trusted
/// comment. The same key and the same pre-hashed format as [`verify_file`], for a program that is read once into memory so
/// that what is checked is what is then written (Dyno's elevated helper install); no version is announced for it, the
/// comment is the caller's to judge.
///
/// # Errors
/// [`VerifyError::Invalid`] for a signature that is unreadable, from another key, legacy or not valid for `bytes`.
pub fn verify_bytes(key: &UpdateKey, bytes: &[u8], signature: &str) -> Result<String, VerifyError> {
    let invalid = |detail: String| VerifyError::Invalid(UpdateError::SignatureInvalid { detail });
    let text = decode_text(signature, "the signature").map_err(invalid)?;
    let sig = Signature::decode(&text)
        .map_err(|e| invalid(format!("the signature cannot be read ({e})")))?;
    key.0.verify(bytes, &sig, false).map_err(|e| {
        invalid(match e {
            minisign_verify::Error::UnexpectedKeyId => {
                "it was signed with another key than this app's".to_string()
            }
            _ => "the file does not match its signature".to_string(),
        })
    })?;
    Ok(sig.trusted_comment().to_string())
}

/// Hands the file's bytes to the verifier, counting them in the job's phase; a cancel ends the copy.
struct Feed<'a, 'k> {
    verifier: &'a mut minisign_verify::StreamVerifier<'k>,
    ctx: Option<&'a JobContext>,
}

impl std::io::Write for Feed<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(ctx) = self.ctx {
            ctx.check()
                .map_err(|_| std::io::Error::other("cancelled"))?;
            ctx.add(buf.len() as u64);
        }
        self.verifier.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Why [`verify_file`] did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    /// The signature is not valid for this file, key or version ([`UpdateError::SignatureInvalid`]).
    Invalid(UpdateError),
    /// The signature is valid, and it is not one for a package of this app; says what it is for.
    OtherProduct(String),
    /// The file could not be read.
    Io(String),
    /// The job was cancelled.
    Cancelled,
}

impl VerifyError {
    /// The update error to show (a cancel is not one: callers handle it first, and it maps to `Busy`).
    pub fn into_update_error(self) -> UpdateError {
        match self {
            VerifyError::Invalid(e) => e,
            VerifyError::OtherProduct(detail) => UpdateError::SignatureInvalid { detail },
            VerifyError::Io(detail) => UpdateError::Storage { detail },
            VerifyError::Cancelled => UpdateError::Busy {
                detail: "The signature check was cancelled.".into(),
            },
        }
    }
}

fn decode_text(b64: &str, what: &str) -> Result<String, String> {
    let b64 = b64.trim();
    if b64.is_empty() || b64.len() > MAX_TEXT {
        return Err(format!("{what} is empty or too long"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| format!("{what} is not base64"))?;
    String::from_utf8(bytes).map_err(|_| format!("{what} is not text"))
}
