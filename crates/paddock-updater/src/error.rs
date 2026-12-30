//! Typed update errors: what went wrong, said for the user, with the next step. Errors of the download crate and of the
//! network are classified once, here ([`UpdateError::from_download`], [`UpdateError::from_transport`]); everything after
//! works with [`UpdateError`].

use crate::next::{AGAIN_OR_BY_HAND, FREE_SPACE, Next, Step, again, only};
use crate::packaging::Packaging;
use crate::refusal::Refusal;
use paddock_download::{DownloadError, TransportError, TransportErrorKind, human_bytes};
use serde::Serialize;

/// Update downloads larger than this are refused unless the app sets another limit (an installer is well under 200 MB).
pub const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Why checking, downloading or installing an update failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The build has no update public key (or no release address), so nothing could be verified: updates are off.
    NotAvailable,
    /// No network (the server's name could not be resolved, or no route).
    Offline,
    /// The update server did not answer, timed out or failed.
    Unreachable {
        detail: String,
    },
    /// The server answered without release information (no published release, or a 404).
    NoRelease,
    /// The release has no update for this platform.
    NoPlatform {
        detail: String,
    },
    /// The release information is malformed or does not pass validation; it is not used.
    InvalidManifest {
        detail: String,
    },
    /// The downloaded update does not carry a valid signature from the app's signing key, or the signature was made for
    /// another version than the one announced: refused and deleted.
    SignatureInvalid {
        detail: String,
    },
    /// The update is larger than the download limit.
    TooLarge {
        limit: u64,
    },
    /// There is not enough free space for the download (`detail` says how much is needed and free).
    DiskFull {
        detail: String,
    },
    /// The update could not be stored (the data folder is not writable).
    Storage {
        detail: String,
    },
    InstallFailed {
        detail: String,
    },
    /// The installer refused the update, or the user or the system did. What the user reads is [`Refusal::says`].
    Refused {
        refusal: Refusal,
        way: Packaging,
        /// What was seen; may be empty.
        detail: String,
    },
    /// "Install when the app quits" asked for a copy installed for all users.
    PerMachine,
    /// The request does not fit what the updater is doing now (e.g. downloading twice).
    Busy {
        detail: String,
    },
    /// The request itself is not valid (an unknown release channel).
    Invalid {
        detail: String,
    },
}

/// The wire form: a stable `kind` for the UI's actions, plus texts it shows as they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdateErrorDto {
    pub kind: UpdateErrorKind,
    pub message: String,
    pub next_step: String,
    pub detail: Option<String>,
}

/// The kind of an [`UpdateError`] on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum UpdateErrorKind {
    NotAvailable,
    Offline,
    Unreachable,
    NoRelease,
    NoPlatform,
    InvalidManifest,
    SignatureInvalid,
    TooLarge,
    DiskFull,
    Storage,
    InstallFailed,
    NotInstalled,
    Declined,
    PerMachine,
    Busy,
    Invalid,
}

impl UpdateError {
    pub fn kind(&self) -> UpdateErrorKind {
        use UpdateErrorKind as K;
        match self {
            UpdateError::NotAvailable => K::NotAvailable,
            UpdateError::Offline => K::Offline,
            UpdateError::Unreachable { .. } => K::Unreachable,
            UpdateError::NoRelease => K::NoRelease,
            UpdateError::NoPlatform { .. } => K::NoPlatform,
            UpdateError::InvalidManifest { .. } => K::InvalidManifest,
            UpdateError::SignatureInvalid { .. } => K::SignatureInvalid,
            UpdateError::TooLarge { .. } => K::TooLarge,
            UpdateError::DiskFull { .. } => K::DiskFull,
            UpdateError::Storage { .. } => K::Storage,
            UpdateError::InstallFailed { .. } => K::InstallFailed,
            UpdateError::Refused { refusal, .. } => match refusal {
                Refusal::SignatureInvalid | Refusal::WrongProduct => K::SignatureInvalid,
                Refusal::DiskFull => K::DiskFull,
                Refusal::Declined => K::Declined,
                _ => K::NotInstalled,
            },
            UpdateError::PerMachine => K::PerMachine,
            UpdateError::Busy { .. } => K::Busy,
            UpdateError::Invalid { .. } => K::Invalid,
        }
    }

    pub fn message(&self) -> String {
        match self {
            UpdateError::NotAvailable => "Updates are not available in this build.".into(),
            UpdateError::Offline => "The network could not be reached.".into(),
            UpdateError::Unreachable { .. } => "The update server could not be reached.".into(),
            UpdateError::NoRelease => "The update server has no release information.".into(),
            UpdateError::NoPlatform { .. } => {
                "The latest release has no update for this system.".into()
            }
            UpdateError::InvalidManifest { .. } => {
                "The update information from the server is invalid, so it was ignored.".into()
            }
            UpdateError::SignatureInvalid { .. } => {
                "The update's signature is not valid, so the update was refused.".into()
            }
            UpdateError::TooLarge { limit } => {
                format!(
                    "The update is larger than {}, so it was not downloaded.",
                    human_bytes(*limit)
                )
            }
            UpdateError::DiskFull { .. } => "There is not enough disk space for the update.".into(),
            UpdateError::Storage { .. } => "The update could not be saved.".into(),
            UpdateError::InstallFailed { .. } => "The update could not be installed.".into(),
            UpdateError::Refused {
                refusal,
                way,
                detail,
            } => {
                let says = refusal.says(*way);
                let mut text = format!("Not installed: {}", says.what);
                if !detail.is_empty() {
                    text = format!("{} ({detail}).", text.trim_end_matches('.'));
                }
                match says.log {
                    Some(log) => format!("{text} {log}"),
                    None => text,
                }
            }
            UpdateError::PerMachine => crate::install::PER_MACHINE_NO_QUIT_INSTALL.into(),
            UpdateError::Busy { detail } | UpdateError::Invalid { detail } => detail.clone(),
        }
    }

    /// What helps, and what of it the window can do.
    pub fn next(&self) -> Next {
        const LATER: &[Step] = &[Step::Again, Step::Releases];
        const LOOK: &[Step] = &[Step::Releases];
        match self {
            UpdateError::NotAvailable => Next::new(
                LOOK,
                "This build was made without an update signing key, so it cannot verify updates. Download new versions from the releases page.",
            ),
            UpdateError::Offline => {
                again("Check your internet connection or proxy, then click {again}.")
            }
            UpdateError::Unreachable { .. } => Next::new(
                LATER,
                "Click {again} later. If it keeps failing, download the new version from the releases page.",
            ),
            UpdateError::NoRelease => Next::new(
                LATER,
                "There may be no published release yet. Click {again} later, or look at the releases page.",
            ),
            UpdateError::NoPlatform { .. } => Next::new(
                LOOK,
                "Download the installer for your system from the releases page.",
            ),
            UpdateError::InvalidManifest { .. } => {
                again("Click {again} later. If this happens again, report it to the maintainers.")
            }
            UpdateError::SignatureInvalid { .. } => Next::new(
                &[Step::Check],
                "The download was deleted. Don't install it by hand. Click {check}, and report this to the maintainers if it happens again.",
            ),
            UpdateError::TooLarge { .. } => {
                Next::new(LOOK, "Download the installer from the releases page.")
            }
            UpdateError::DiskFull { .. } => FREE_SPACE,
            UpdateError::Storage { .. } => {
                again("Check that the app's data folder can be written, then click {again}.")
            }
            UpdateError::InstallFailed { .. } => AGAIN_OR_BY_HAND,
            UpdateError::Refused { refusal, way, .. } => refusal.says(*way).next,
            UpdateError::PerMachine => only("Install the update when it is ready."),
            UpdateError::Busy { .. } => only("Wait for the current step to finish."),
            UpdateError::Invalid { .. } => only("Choose one of the options offered."),
        }
    }

    /// [`next`](Self::next) as text, for a surface without labels of its own.
    pub fn next_step(&self) -> String {
        self.next().text(|step| step.label().into())
    }

    pub fn detail(&self) -> Option<String> {
        match self {
            UpdateError::Unreachable { detail }
            | UpdateError::NoPlatform { detail }
            | UpdateError::InvalidManifest { detail }
            | UpdateError::SignatureInvalid { detail }
            | UpdateError::DiskFull { detail }
            | UpdateError::Storage { detail }
            | UpdateError::InstallFailed { detail } => Some(detail.clone()),
            _ => None,
        }
    }

    /// A download can simply be tried again (not after a refused signature or a size over the limit: check again first).
    pub fn retry_download(&self) -> bool {
        !matches!(
            self.kind(),
            UpdateErrorKind::SignatureInvalid
                | UpdateErrorKind::TooLarge
                | UpdateErrorKind::NotAvailable
        )
    }

    pub fn to_dto(&self) -> UpdateErrorDto {
        UpdateErrorDto {
            kind: self.kind(),
            message: self.message(),
            next_step: self.next_step(),
            detail: self.detail(),
        }
    }

    /// A failed request for the release information (no status line).
    pub fn from_transport(e: &TransportError) -> UpdateError {
        match e.kind {
            TransportErrorKind::Connect if looks_offline(&e.message) => UpdateError::Offline,
            _ => UpdateError::Unreachable {
                detail: e.to_string(),
            },
        }
    }

    /// A failed update download. A cancel is not an error of the update (the caller handles it first); it maps to `Busy`.
    pub fn from_download(e: &DownloadError) -> UpdateError {
        let detail = e.to_string();
        match e {
            DownloadError::Network { detail: d, .. } if looks_offline(d) => UpdateError::Offline,
            DownloadError::TooLarge { limit, .. } | DownloadError::ReplyTooLarge { limit, .. } => {
                UpdateError::TooLarge { limit: *limit }
            }
            DownloadError::DiskFull | DownloadError::NotEnoughSpace { .. } => {
                UpdateError::DiskFull { detail }
            }
            DownloadError::Io(_) => UpdateError::Storage { detail },
            DownloadError::InvalidRequest(_) => UpdateError::InvalidManifest { detail },
            DownloadError::Cancelled(_) => UpdateError::Busy { detail },
            _ => UpdateError::Unreachable { detail },
        }
    }
}

impl From<UpdateError> for UpdateErrorDto {
    fn from(e: UpdateError) -> UpdateErrorDto {
        e.to_dto()
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.detail() {
            Some(d) => write!(f, "{} ({d})", self.message()),
            None => f.write_str(&self.message()),
        }
    }
}

impl std::error::Error for UpdateError {}

impl Serialize for UpdateError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_dto().serialize(s)
    }
}

/// A connection failure that means "no network" rather than "server down": name resolution failed, or no route.
pub fn looks_offline(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "dns error",
        "failed to lookup address",
        "no such host is known",
        "name or service not known",
        "nodename nor servname",
        "temporary failure in name resolution",
        "network is unreachable",
        "no route to host",
    ]
    .iter()
    .any(|p| t.contains(p))
}

#[cfg(test)]
mod per_machine_tests {
    use super::*;

    #[test]
    fn the_hand_off_errors_have_kinds_texts_and_next_steps_that_name_the_button() {
        let refused = |refusal, detail: &str| UpdateError::Refused {
            refusal,
            way: Packaging::Setup,
            detail: detail.into(),
        };
        let declined = refused(Refusal::Declined, "");
        assert_eq!(declined.kind(), UpdateErrorKind::Declined);
        assert_eq!(
            declined.message(),
            "Not installed: Windows permission was declined."
        );
        assert!(declined.next_step().contains("Try again"));
        let refused = refused(Refusal::NotStarted, "error 2");
        assert_eq!(refused.kind(), UpdateErrorKind::NotInstalled);
        assert_eq!(
            refused.message(),
            "Not installed: The setup program could not be started (error 2)."
        );
        assert!(refused.next_step().contains("Try again"));
        let quit = UpdateError::PerMachine;
        assert_eq!(quit.kind(), UpdateErrorKind::PerMachine);
        assert!(quit.message().contains("click Install"));
        assert!(!quit.next_step().is_empty());
        for e in [declined, refused, quit] {
            assert_eq!(e.to_dto().kind, e.kind());
            assert_eq!(e.to_string(), e.message(), "no detail to add");
        }
    }
}
