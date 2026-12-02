//! Whether a client may trust the server it reached on a system endpoint (ADR 0027 §2, "pipe squatting"). While the real
//! server is not running, any local process can create the fixed name first and answer in its place. The client therefore
//! checks, before it sends anything, who owns what it is talking to. The decisions are pure; the OS reads (a pipe's owner
//! through `GetSecurityInfo`, a folder's `fstat`, the socket's peer uid) are thin and live in `endpoint`.

use std::fmt;

/// The SID of the LocalSystem account: the only acceptable owner of a system pipe.
pub const SYSTEM_SID: &str = "S-1-5-18";

/// Why a server is not trusted. Each variant is a refusal: the caller treats the service as missing and logs this text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Untrusted {
    /// Windows: the pipe's owner is not SYSTEM (a squatter, or a server whose descriptor lacks `O:SY`).
    PipeOwner {
        /// The owner's SID.
        owner: String,
    },
    /// Unix: the socket's folder is not owned by the account the server runs as (root).
    FolderOwner {
        /// The folder's owner uid.
        uid: u32,
    },
    /// Unix: the socket's folder can be changed by someone else (a group or world write bit).
    FolderWritable {
        /// The folder's permission bits.
        mode: u32,
    },
    /// Unix: the process holding the socket does not run as the expected account.
    ServerAccount {
        /// The listener's uid.
        uid: u32,
    },
    /// Windows: the process serving the pipe runs as another account (checked before the token is sent, ADR 0092 DF-3).
    ServerSid {
        /// The server process's account SID.
        sid: String,
    },
    /// Unix: a live service already answers on the socket (the connect probe), so this one did not take it over.
    AlreadyServed {
        /// The socket path.
        path: String,
    },
    /// A fact needed for the check could not be read; the server is not trusted.
    Unreadable {
        /// What was being read.
        what: &'static str,
        /// The OS error text.
        cause: String,
    },
}

impl fmt::Display for Untrusted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Untrusted::PipeOwner { owner } => write!(
                f,
                "something other than the expected service answered on its pipe (owner {owner}, expected {SYSTEM_SID})"
            ),
            Untrusted::FolderOwner { uid } => write!(
                f,
                "the socket's folder is owned by uid {uid}, not by the service's account"
            ),
            Untrusted::FolderWritable { mode } => write!(
                f,
                "the socket's folder (mode {mode:04o}) can be changed by other accounts"
            ),
            Untrusted::ServerAccount { uid } => write!(
                f,
                "the socket is served by uid {uid}, not by the service's account"
            ),
            Untrusted::ServerSid { sid } => write!(
                f,
                "the pipe is served by another account ({sid}), not by yours"
            ),
            Untrusted::AlreadyServed { path } => {
                write!(f, "{path} is already in use by a running service")
            }
            Untrusted::Unreadable { what, cause } => {
                write!(f, "the server could not be checked ({what}: {cause})")
            }
        }
    }
}

impl std::error::Error for Untrusted {}

impl Untrusted {
    /// A system endpoint that could not be created: the OS error, by name and number (231 on Windows means the name is
    /// taken, which is what a squatter that got there first looks like).
    pub(crate) fn create_failed(e: std::io::Error) -> Untrusted {
        Untrusted::Unreadable {
            what: "create the endpoint",
            cause: format!(
                "{e} ({:?} os error {})",
                e.kind(),
                e.raw_os_error().unwrap_or(0)
            ),
        }
    }
}

/// The pipe owner must be SYSTEM, compared as the SID string the OS returns (case of the `S` is fixed by the OS).
pub fn check_pipe_owner(owner_sid: &str) -> Result<(), Untrusted> {
    if owner_sid.eq_ignore_ascii_case(SYSTEM_SID) {
        Ok(())
    } else {
        Err(Untrusted::PipeOwner {
            owner: owner_sid.to_string(),
        })
    }
}

/// The socket's folder must belong to `expected_uid` (root for a system service) and have no group or world write bit. The
/// decision is the family's one folder-trust rule, `paddock_env::decide`.
pub fn check_socket_folder(owner_uid: u32, mode: u32, expected_uid: u32) -> Result<(), Untrusted> {
    paddock_env::decide(
        paddock_env::FolderFacts {
            uid: owner_uid,
            mode,
        },
        expected_uid,
    )
    .map_err(Untrusted::from)
}

impl From<paddock_env::Refusal> for Untrusted {
    fn from(r: paddock_env::Refusal) -> Untrusted {
        use paddock_env::Refusal;
        match r {
            Refusal::OtherOwner { uid } => Untrusted::FolderOwner { uid },
            Refusal::OpenToOthers { mode } => Untrusted::FolderWritable {
                mode: mode & 0o7777,
            },
            Refusal::Unreadable { what, cause } => Untrusted::Unreadable { what, cause },
            Refusal::Symlink => Untrusted::Unreadable {
                what: "open the socket's folder",
                cause: "it is a symbolic link".into(),
            },
            Refusal::NotAFolder => Untrusted::Unreadable {
                what: "open the socket's folder",
                cause: "it is not a folder".into(),
            },
            // The refusals of `paddock_env::private` (ACL, owner SID, file, parent, reparse point): `decide` never returns them, but
            // each is named here so a new variant is a compile error, not a silent default.
            other @ (Refusal::OpenToOthersAcl { .. }
            | Refusal::OtherOwnerAccount { .. }
            | Refusal::NotAFile
            | Refusal::Parent(_)
            | Refusal::ReparsePoint) => Untrusted::Unreadable {
                what: "check the socket's folder",
                cause: other.to_string(),
            },
        }
    }
}

/// The account holding the listening socket must be `expected_uid`.
pub fn check_server_account(uid: u32, expected_uid: u32) -> Result<(), Untrusted> {
    if uid == expected_uid {
        Ok(())
    } else {
        Err(Untrusted::ServerAccount { uid })
    }
}

/// Windows, the twin of [`check_server_account`]: the account of the process serving a pipe must be the client's own (compared as
/// the SID strings the OS returns).
pub fn check_server_sid(server_sid: &str, own_sid: &str) -> Result<(), Untrusted> {
    if server_sid.eq_ignore_ascii_case(own_sid) {
        Ok(())
    } else {
        Err(Untrusted::ServerSid {
            sid: server_sid.to_string(),
        })
    }
}

/// The SID of the Administrators group: an elevated process's pipe is owned by it (Windows sets the default owner of an elevated
/// token to the group).
pub const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

/// Windows: a pipe's owner must be the client's own account or Administrators (compared as SID strings).
pub fn check_pipe_owner_is(owner_sid: &str, own_sid: &str) -> Result<(), Untrusted> {
    if owner_sid.eq_ignore_ascii_case(own_sid) || owner_sid.eq_ignore_ascii_case(ADMINISTRATORS_SID)
    {
        Ok(())
    } else {
        Err(Untrusted::PipeOwner {
            owner: owner_sid.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipe_owned_by_us_or_by_administrators_passes_and_another_owner_does_not() {
        let me = "S-1-5-21-1-2-3-1001";
        assert_eq!(check_pipe_owner_is(me, me), Ok(()));
        assert_eq!(check_pipe_owner_is(ADMINISTRATORS_SID, me), Ok(()));
        assert!(check_pipe_owner_is("S-1-5-21-1-2-3-1002", me).is_err());
        assert!(check_pipe_owner_is("S-1-1-0", me).is_err());
    }

    #[test]
    fn a_pipe_served_by_another_account_is_refused_and_one_served_by_ours_is_not() {
        let me = "S-1-5-21-1-2-3-1001";
        assert_eq!(check_server_sid(me, me), Ok(()));
        assert_eq!(
            check_server_sid("s-1-5-21-1-2-3-1001", me),
            Ok(()),
            "the case of the S is the OS's"
        );
        let e = check_server_sid("S-1-5-21-1-2-3-1002", me).unwrap_err();
        assert_eq!(
            e,
            Untrusted::ServerSid {
                sid: "S-1-5-21-1-2-3-1002".into()
            }
        );
        assert!(e.to_string().contains("another account"));
        assert!(
            check_server_sid("S-1-5-18", me).is_err(),
            "SYSTEM is not our account either"
        );
    }

    #[test]
    fn a_refusal_of_the_private_type_stays_readable() {
        use paddock_env::Refusal;
        let acl = Refusal::OpenToOthersAcl {
            who: "S-1-1-0".into(),
        };
        for r in [
            Refusal::NotAFile,
            Refusal::ReparsePoint,
            Refusal::OtherOwnerAccount {
                who: "S-1-5-18".into(),
            },
            Refusal::Parent(Box::new(acl.clone())),
            acl,
        ] {
            let cause = r.to_string();
            let e = Untrusted::from(r);
            assert_eq!(
                e,
                Untrusted::Unreadable {
                    what: "check the socket's folder",
                    cause
                }
            );
        }
    }

    #[test]
    fn only_system_may_own_the_pipe() {
        assert!(check_pipe_owner("S-1-5-18").is_ok());
        assert!(check_pipe_owner("s-1-5-18").is_ok());
        for squatter in ["S-1-5-32-544", "S-1-5-21-1-2-3-1001", "S-1-5-180", ""] {
            let e = check_pipe_owner(squatter).unwrap_err();
            assert_eq!(
                e,
                Untrusted::PipeOwner {
                    owner: squatter.into()
                }
            );
            assert!(
                e.to_string()
                    .contains("something other than the expected service")
            );
            assert!(e.to_string().contains(squatter));
        }
    }

    #[test]
    fn the_socket_folder_must_be_the_services_and_closed() {
        assert!(check_socket_folder(0, 0o755, 0).is_ok());
        assert!(check_socket_folder(0, 0o1755, 0).is_ok());
        assert_eq!(
            check_socket_folder(501, 0o755, 0),
            Err(Untrusted::FolderOwner { uid: 501 })
        );
        assert_eq!(
            check_socket_folder(0, 0o775, 0),
            Err(Untrusted::FolderWritable { mode: 0o775 })
        );
        assert_eq!(
            check_socket_folder(0, 0o757, 0),
            Err(Untrusted::FolderWritable { mode: 0o757 })
        );
        assert!(
            check_socket_folder(0, 0o777, 0)
                .unwrap_err()
                .to_string()
                .contains("0777")
        );
        assert!(
            check_socket_folder(5, 0o700, 0)
                .unwrap_err()
                .to_string()
                .contains("uid 5")
        );
    }

    #[test]
    fn a_failed_create_names_the_os_error() {
        let e = Untrusted::create_failed(std::io::Error::from_raw_os_error(17));
        assert!(
            e.to_string().contains("create the endpoint") && e.to_string().contains("os error 17"),
            "{e}"
        );
        let e = Untrusted::create_failed(std::io::Error::other("no code"));
        assert!(e.to_string().contains("os error 0"), "{e}");
    }

    #[test]
    fn the_listener_must_run_as_the_services_account() {
        assert!(check_server_account(0, 0).is_ok());
        let e = check_server_account(501, 0).unwrap_err();
        assert!(e.to_string().contains("uid 501"));
        let u = Untrusted::Unreadable {
            what: "GetSecurityInfo",
            cause: "denied".into(),
        };
        assert!(u.to_string().contains("GetSecurityInfo") && u.to_string().contains("denied"));
    }
}
