//! Who is on the other end of a connection, and what that caller may ask (rule 77, ER-38; ADR 0004). The Windows service runs
//! as LocalSystem and its pipe admits every interactive user, so the pipe's ACL alone decides nothing about a request.
//!
//! A request that changes what runs ([`Request::requires_admin`]: runners, their programs, folders, sessions and environment,
//! a runner's `config.yaml`, a registration, the version a runner is pinned to) is accepted only from an **elevated
//! administrator**: the caller's own token, read from the pipe (`ImpersonateNamedPipeClient`, never a process id: rule 53),
//! has the Administrators group enabled. An administrator's UAC-filtered token (the group is "deny only") is an unelevated
//! process of that user and does not count: it is exactly what any program the user runs has. Any other request that changes
//! something (start, stop, drain, ...) needs a caller the OS could identify; a caller that cannot be identified is refused
//! (fail closed). Reads stay open to the pipe's users.
//!
//! **The guard (user decision 433, fail closed).** A request reaches the supervisor only as an [`AuthorisedRequest`], and the
//! only function that makes one is [`authorise`]: its fields are private to this module, so a handler that takes the type
//! cannot be reached without the check, and the compiler, not a pattern search, refuses a path around it. [`Caller::local`]
//! exists only on Unix (the socket is the user's own: mode 0600 in a 0700 folder, the service runs as that user) and in
//! tests, so a Windows service build cannot name a caller that skips the question.
//!
//! The decision is pure ([`classify`], [`authorise`]); only [`level_of_pipe`] reads the OS (Windows only: the elevated
//! behaviour is "elevated, not measured" on a developer machine and runs on CI's Windows runner).

use paddock_ipc::identity::{identify, AccountId, AdminEvidence, AdminRule, RawPeer, TokenAdmin};
use pitcrew_core::protocol::{ErrorCode, Request, ServiceError};

/// What the service knows about the caller of one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The transport itself limits who can connect to the service's own user (a Unix socket, tests): no more to ask.
    #[cfg(any(unix, test, feature = "test-support"))]
    Local,
    /// An elevated administrator (the account's SID, for the log).
    Elevated(String),
    /// Anyone else the pipe lets in: a standard user, or an administrator's filtered token (the account's SID).
    Standard(String),
    /// The OS did not say who it is (the reason, for the log): it may read, never change.
    Unreadable(String),
}

impl Caller {
    /// The caller of a connection the transport already limited to the service's own user. Not compiled into a Windows
    /// service build, where the pipe admits other accounts.
    #[cfg(any(unix, test, feature = "test-support"))]
    pub fn local() -> Caller {
        Caller::Local
    }

    /// Whether the caller may send requests that change what runs.
    fn may_change_what_runs(&self) -> bool {
        match self {
            #[cfg(any(unix, test, feature = "test-support"))]
            Caller::Local => true,
            Caller::Elevated(_) => true,
            Caller::Standard(_) | Caller::Unreadable(_) => false,
        }
    }

    /// Whether the caller was identified (or needs no identity): anyone else may not even operate a runner.
    fn is_identified(&self) -> bool {
        !matches!(self, Caller::Unreadable(_))
    }

    /// A short phrase for the service log: the account, never request content.
    pub fn describe(&self) -> String {
        match self {
            #[cfg(any(unix, test, feature = "test-support"))]
            Caller::Local => "a local caller".into(),
            Caller::Elevated(sid) => format!("an elevated administrator ({sid})"),
            Caller::Standard(sid) => format!("a caller without elevated administrator rights ({sid})"),
            Caller::Unreadable(why) => format!("a caller that could not be identified ({why})"),
        }
    }
}

/// A request the caller check let through: the only thing the supervisor accepts. Only [`authorise`] makes one.
#[derive(Debug)]
pub struct AuthorisedRequest {
    request: Request,
}

impl AuthorisedRequest {
    /// The request.
    pub fn into_request(self) -> Request {
        self.request
    }
}

/// The caller the facts of the pipe's client describe. Pure.
pub fn classify(raw: RawPeer) -> Caller {
    let admin = matches!(raw.admin, AdminEvidence::Token(TokenAdmin::Admin { .. }));
    let caller = identify(raw, &AdminRule::default());
    let account = match caller.account() {
        AccountId::Sid(sid) => sid.clone(),
        other => other.to_string(),
    };
    if admin && caller.is_admin() && caller.elevated() == Some(true) {
        Caller::Elevated(account)
    } else {
        Caller::Standard(account)
    }
}

/// The one check every request passes before the supervisor sees it: a read for anyone the pipe lets in, a request that
/// changes something for an identified caller, a request that changes what runs for an elevated administrator.
///
/// # Errors
/// [`ErrorCode::PermissionDenied`] with a message that says what to do.
pub fn authorise(request: Request, caller: &Caller) -> Result<AuthorisedRequest, ServiceError> {
    if request.mutates() {
        if !caller.is_identified() {
            return Err(ServiceError::new(
                ErrorCode::PermissionDenied,
                "the service could not tell who is asking, so it changes nothing; try again, and see the service log if it persists",
            ));
        }
        if request.requires_admin() && !caller.may_change_what_runs() {
            return Err(ServiceError::new(
                ErrorCode::PermissionDenied,
                "Changing the runners needs administrator rights: run Pitcrew as administrator and try again",
            ));
        }
    }
    Ok(AuthorisedRequest { request })
}

/// The caller on the server end of a connected pipe instance (the client has sent its first bytes). Windows only.
#[cfg(windows)]
pub fn level_of_pipe(pipe: std::os::windows::io::RawHandle) -> Caller {
    match paddock_ipc::endpoint::raw_peer_of_pipe(pipe) {
        Ok(raw) => classify(raw),
        Err(e) => Caller::Unreadable(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_ipc::identity::AuditHint;
    use pitcrew_core::names::RunnerName;

    const SID: &str = "S-1-5-21-1-2-3-1001";

    fn raw(token: TokenAdmin) -> RawPeer {
        RawPeer {
            account: AccountId::Sid(SID.into()),
            admin: AdminEvidence::Token(token),
            audit: AuditHint::default(),
        }
    }

    fn stop() -> Request {
        Request::Stop {
            runner: RunnerName::parse("a").unwrap(),
        }
    }

    fn save() -> Request {
        Request::SaveSettings {
            config: pitcrew_core::config::Config::default(),
        }
    }

    #[test]
    fn only_an_elevated_administrator_token_counts() {
        assert_eq!(classify(raw(TokenAdmin::Admin { elevated: true })), Caller::Elevated(SID.into()));
        assert_eq!(
            classify(raw(TokenAdmin::Admin { elevated: false })),
            Caller::Standard(SID.into()),
            "a UAC-filtered administrator is any program the user runs"
        );
        assert_eq!(classify(raw(TokenAdmin::NotAdmin)), Caller::Standard(SID.into()));
    }

    #[test]
    fn the_account_is_named_in_the_log_line_and_no_request_content() {
        assert!(Caller::Standard(SID.into()).describe().contains(SID));
        assert!(Caller::Elevated(SID.into()).describe().contains(SID));
    }

    #[test]
    fn a_caller_that_cannot_be_identified_cannot_change_anything() {
        let nobody = Caller::Unreadable("OpenThreadToken: denied".into());
        let e = authorise(stop(), &nobody).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied, "not even operating a runner");
        assert!(e.message.contains("could not tell who"), "{}", e.message);
        assert!(authorise(save(), &nobody).is_err());
        assert!(authorise(Request::Status, &nobody).is_ok(), "reading needs no identity");
    }

    #[test]
    fn a_request_that_changes_what_runs_needs_an_elevated_administrator() {
        let standard = Caller::Standard(SID.into());
        let e = authorise(save(), &standard).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.message.contains("administrator"), "{}", e.message);
        assert!(authorise(save(), &Caller::Elevated(SID.into())).is_ok());
        assert!(authorise(save(), &Caller::local()).is_ok());
        assert!(
            authorise(stop(), &standard).is_ok(),
            "stopping a runner is open to the pipe's users"
        );
        assert!(authorise(Request::Status, &standard).is_ok());
    }

    /// Every request is judged in one of the three ways, and the verdict for each caller is the documented one. The control
    /// shows the table can fail: a standard caller is refused the admin requests.
    #[test]
    fn the_verdict_table_holds_for_every_kind_of_request() {
        let standard = Caller::Standard(SID.into());
        for (request, admin) in [(save(), true), (stop(), false), (Request::Status, false)] {
            assert_eq!(authorise(request.clone(), &standard).is_err(), admin, "{request:?}");
        }
        let unreadable = Caller::Unreadable("x".into());
        for request in [save(), stop()] {
            assert!(authorise(request, &unreadable).is_err());
        }
    }
}
