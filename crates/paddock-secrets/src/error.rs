use std::fmt;

/// Why a credential operation failed. Messages say what to fix and never contain a secret value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretsError {
    /// The scope or key is not acceptable.
    InvalidName(String),
    /// The value is empty, too long or has control characters.
    InvalidValue(String),
    /// The credential store cannot be reached (no Secret Service in a container, a locked keychain).
    Unavailable(String),
    /// The store refused this one operation.
    Failed(String),
    /// The fallback file is readable by others; it is refused until fixed.
    InsecureFile(String),
    /// **The new value is saved**; an older copy of it in the fallback file could not be deleted, and why. That copy answers as
    /// soon as the credential store is not available, so the user has to know.
    OldCopyLeft(String),
    /// **The copy in the fallback file is deleted**; the credential store could not be asked, and why, so whether the value is still
    /// there is not known. The same answer comes on a computer that has no credential store: the system's libraries report both alike
    /// (keyring says `NoDefaultStore` whenever the store could not be started). The caller decides: an app that knows its value was
    /// only ever in the file may go on; every other one shows it.
    StoreNotAsked(String),
}

impl SecretsError {
    /// The text every app used to write by hand.
    pub fn unavailable(detail: impl fmt::Display) -> SecretsError {
        SecretsError::Unavailable(format!("the credential store is not available: {detail}"))
    }

    /// Whether a `set` that answered this error has saved the new value all the same (an older copy is left): a caller doesn't say "not
    /// saved" then, and goes on with the new value.
    pub fn value_saved(&self) -> bool {
        matches!(self, SecretsError::OldCopyLeft(_))
    }
}

impl fmt::Display for SecretsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretsError::InvalidName(m)
            | SecretsError::InvalidValue(m)
            | SecretsError::Unavailable(m)
            | SecretsError::Failed(m) => f.write_str(m),
            SecretsError::InsecureFile(p) => write!(
                f,
                "{p} can be read by other users; set its mode to 0600 and try again"
            ),
            SecretsError::OldCopyLeft(why) => write!(
                f,
                "the new value is saved, but an older copy of it in a file could not be deleted ({why}). The older copy may be \
                 used when the credential store is not available. Save the value once more: that tries again to delete it."
            ),
            SecretsError::StoreNotAsked(why) => write!(
                f,
                "the copy in the file is deleted, but whether the value is still in the credential store is not known ({why}). Delete \
                 it once more when the credential store is available. On a computer without one there is nothing more to do."
            ),
        }
    }
}

impl std::error::Error for SecretsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_say_what_to_fix() {
        assert_eq!(
            SecretsError::InvalidName("bad name".into()).to_string(),
            "bad name"
        );
        assert_eq!(
            SecretsError::unavailable("locked").to_string(),
            "the credential store is not available: locked"
        );
        assert!(
            SecretsError::InsecureFile("/x/y".into())
                .to_string()
                .contains("0600")
        );
    }
}
