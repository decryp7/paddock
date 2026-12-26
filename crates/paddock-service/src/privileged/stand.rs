//! What an installer knows about the service, and what it may do with it.

use super::files::Violation;
use super::trust::{Reason, Untrusted};
use crate::backend::{Inspection, Job, Registration};
use crate::port::RegisterError;

/// What the OS holds before an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Before {
    /// Nothing.
    Nothing,
    /// A registration of the program that is installed here. It is stopped, stays, and is set up again.
    Own,
    /// A registration of another program (a 0.x helper), or only a job. It is removed first.
    Others,
}

/// Proof that a registration is of no use. The installer removes one only with it, and only what the OS answered makes one:
/// a question it did not answer removes nothing. A service that was there before an update goes only for what was read about it
/// ([`ProvenBad::removes`]). One removal stands before it, in the Windows backend: a service that was never started and
/// that is not what was written, or that nobody could check, is deleted there (`WindowsService::take_back`).
#[derive(Debug)]
pub(super) struct ProvenBad(Shown);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// It starts another program, or one that others could change, or the registration or the program is not what was written.
    WrongProgram,
    /// The OS didn't take it, doesn't start it, wants an approval or has it switched off. The program is right.
    NotInUse,
}

const WRONG: ProvenBad = ProvenBad(Shown::WrongProgram);

impl ProvenBad {
    /// Whether a registration goes for this. A new one that isn't in use is taken back. One that was ours before stays: a step that failed
    /// and a switch that the person set are no fault of the service.
    pub(super) fn removes(&self, before: Before) -> bool {
        match self.0 {
            Shown::WrongProgram => true,
            Shown::NotInUse => before != Before::Own,
        }
    }

    /// From a look at a registration that did not pass: `None` when the look doesn't show what is registered or whether it runs.
    pub(super) fn seen(look: &Inspection) -> Option<Self> {
        // No `_` for a state, here and below: a new one has to be judged by whoever adds it.
        match (&look.registration, look.job) {
            (Registration::Unavailable(_), _) => None,
            (
                Registration::Registered | Registration::NeedsApproval | Registration::SwitchedOff,
                _,
            ) if look.points_here == Some(false) => Some(WRONG),
            (Registration::Registered, Job::Unknown) => None,
            (
                Registration::Registered,
                Job::Absent | Job::Running | Job::NotRunning | Job::Refused | Job::Failed(_),
            )
            | (Registration::Absent | Registration::NeedsApproval | Registration::SwitchedOff, _) => {
                Some(Self(Shown::NotInUse))
            }
        }
    }

    /// The folder or the program could be changed by others, or isn't there.
    pub(super) fn unprotected(_: &Violation) -> Self {
        WRONG
    }

    /// The same by the trust rule of Windows: `None` when it could not look.
    pub(super) fn untrusted(why: &Untrusted) -> Option<Self> {
        match &why.reason {
            Reason::Unreadable(_) => None,
            Reason::Missing
            | Reason::Link
            | Reason::WrongKind(_)
            | Reason::UntrustedOwner(_)
            | Reason::NullDacl
            | Reason::Grants { .. }
            | Reason::Writable(_)
            | Reason::AclWrite
            | Reason::OutsideRoot
            | Reason::Redirected(_) => Some(WRONG),
        }
    }

    /// The program was read back, and it is not what was written.
    pub(super) fn other_bytes() -> Self {
        WRONG
    }

    /// From a registration that did not go through: only a kind that carries an answer of the OS is a proof.
    pub(super) fn not_written(error: &RegisterError) -> Option<Self> {
        match error {
            RegisterError::Refused(_)
            | RegisterError::NeedsApproval
            | RegisterError::NeedsElevation
            | RegisterError::Declined => Some(Self(Shown::NotInUse)),
            RegisterError::NotAsWritten(look) if look.definition_current == Some(false) => {
                Some(WRONG)
            }
            RegisterError::NotAsWritten(look) => Self::seen(look),
            // The first is taken back already, the second isn't ours.
            RegisterError::UncheckedBeforeStart(_)
            | RegisterError::MadeByAnother(_)
            | RegisterError::NoAnswer(_)
            | RegisterError::StillRunning(_)
            | RegisterError::Unavailable(_) => None,
        }
    }
}
