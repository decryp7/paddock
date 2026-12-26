//! Where an install stands with the service, as one value ([`Stand`]), and the one function that says what happens next ([`next`]). It is pure:
//! the installer asks the system, waits and removes; what it learns comes here as an [`Event`]. A step that failed and an answer that isn't
//! known are events too, so no backend and no step decides about a removal by itself. What the person reads at the end stands in [`End::words`].

use super::files::Violation;
use super::trust::{Reason, Untrusted};
use crate::backend::{Inspection, Job, Registration, Start, Switch};
use crate::port::RegisterError;
use paddock_env::Os;

/// What was there before the new version was registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Was {
    /// No service.
    New,
    /// The service of this program. It stays in every update, unless it is shown to start a wrong program.
    Ours,
    /// A service that this install deleted.
    Gone,
}

/// Where the install stands with the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stand {
    /// Nobody looked yet. An uninstall stays here: it removes whatever is there.
    NotLooked,
    /// Nothing is registered.
    Nothing,
    /// A registration that doesn't stay: another program's (a 0.x helper), a damaged one, or ours with rights that somebody changed.
    Others,
    /// The registration of this program, as it was.
    Ours,
    /// Ours, and the update goes on: it is stopped, or about to be.
    Held {
        /// Only an administrator can start it until the update is done.
        for_administrators: bool,
    },
    /// What was there is deleted.
    Gone,
    /// The new version is registered. What was read right afterwards.
    Written(Was, Box<Inspection>),
    /// The same, but a step gave no answer, and why.
    Unclear(Was, String),
}

/// What the first look found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Found {
    Nothing,
    Others,
    Ours,
}

/// What an install learns.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// The first look, and what the caller wants of the switch.
    Saw(Found, Switch),
    /// The first look gave no answer until its time was up.
    NotSaid,
    /// The service is kept from being started (or this system has nothing to keep).
    HeldBack {
        /// See [`Stand::Held`].
        for_administrators: bool,
    },
    /// Its rights were changed by somebody.
    MustGo,
    /// What was there is deleted.
    Deleted,
    /// Whether it was deleted isn't known.
    MaybeDeleted,
    /// A step was refused or failed, or the job doesn't end; with the proof that it found, if any.
    Failed(Option<ProvenBad>),
    /// The registration was refused, perhaps half way; with the proof.
    NotWritten(Option<ProvenBad>),
    /// The look at the folder and the program after a failure. `None`: they are right, or nobody could look.
    Protection(Option<ProvenBad>),
    /// Somebody else made the service between the look and the step.
    MadeByAnother,
    /// The new service was refused before its first start, and the backend has deleted it.
    TakenBack,
    /// Registered and read back.
    Written(Box<Inspection>),
    /// A step of the registration gave no answer.
    NoAnswer(String),
    /// The read-back: it runs.
    Runs,
    /// The read-back of an update that leaves the switch alone: it is what was written, and the person has switched it off.
    StaysOff,
    /// The read-back says until its time is up neither that it runs nor what is wrong.
    NotKnown,
    /// The removal went through.
    Removed,
    /// It didn't, and why.
    NotRemoved(String),
}

/// What the installer does now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Act {
    /// The next step.
    GoOn,
    /// Can others change the folder or the program? [`Event::Protection`] is the answer.
    LookAtProtection,
    /// Remove the registration. [`Event::Removed`] or [`Event::NotRemoved`] is the answer.
    Remove(ProvenBad),
    /// The install is done.
    Done,
    /// The install ends with an error.
    End(End),
}

/// What is there after an install that ended with an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Nothing was changed.
    Unchanged,
    /// Nothing is registered, so there was nothing to update ([`Switch::Leave`]). Nothing was changed.
    NotInstalled,
    /// No service is registered.
    NothingThere,
    /// The old service was deleted, and there is no new one.
    OldDeleted,
    /// Nobody knows whether the old service was deleted.
    MaybeDeleted,
    /// Another install made the service. It is left alone.
    AnotherWasFaster {
        /// This install had deleted the old service before.
        old_deleted: bool,
    },
    /// The service that was there before stays. The update isn't done.
    Kept {
        /// Only an administrator can start it.
        for_administrators: bool,
    },
    /// The service that was there before was removed, because it starts a wrong program or one that others can change.
    Removed,
    /// A service that has to go could not be removed, and why.
    NotRemoved(String),
    /// The new version is registered, or about to be, and nobody knows whether it runs. It stays.
    NotKnown(Was),
}

/// The one place that says what an install does with the service. `stand` and `act` for every event in every state; a pair that can't happen
/// ends the install and removes nothing.
pub(super) fn next(stand: Stand, event: Event) -> (Stand, Act) {
    // No `_` for a state or an event: a new one has to be judged by whoever adds it.
    match event {
        Event::Saw(Found::Nothing, Switch::Leave) => match stand {
            Stand::NotLooked => (Stand::Nothing, Act::End(End::NotInstalled)),
            other => odd(other),
        },
        Event::Saw(found, _) => match stand {
            Stand::NotLooked => (
                match found {
                    Found::Nothing => Stand::Nothing,
                    Found::Others => Stand::Others,
                    Found::Ours => Stand::Ours,
                },
                Act::GoOn,
            ),
            other => odd(other),
        },
        Event::NotSaid => match stand {
            Stand::NotLooked => (stand, Act::End(End::Unchanged)),
            other => odd(other),
        },
        Event::HeldBack { for_administrators } => match stand {
            Stand::Ours => (Stand::Held { for_administrators }, Act::GoOn),
            other => odd(other),
        },
        Event::MustGo => match stand {
            Stand::Ours => (Stand::Others, Act::GoOn),
            other => odd(other),
        },
        Event::Deleted => match stand {
            Stand::Others | Stand::Held { .. } => (Stand::Gone, Act::GoOn),
            other => odd(other),
        },
        Event::MaybeDeleted => match stand {
            Stand::Held { .. } => (
                Stand::Unclear(Was::Gone, "the delete gave no answer".into()),
                Act::End(End::MaybeDeleted),
            ),
            other => odd(other),
        },
        Event::Failed(bad) => match stand {
            Stand::NotLooked | Stand::Others => (stand, Act::End(End::Unchanged)),
            Stand::Nothing => (stand, Act::End(End::NothingThere)),
            Stand::Gone => (stand, Act::End(End::OldDeleted)),
            Stand::Ours | Stand::Held { .. } => (stand, judged(bad)),
            Stand::Written(was, _) => (stand, refused(was, bad)),
            // It may still come into use.
            Stand::Unclear(was, _) => (
                stand,
                refused(was, bad.filter(|bad| bad.0 == Shown::WrongProgram)),
            ),
        },
        Event::NotWritten(bad) => match stand {
            Stand::Nothing => (stand, refused(Was::New, bad)),
            Stand::Gone => (stand, refused(Was::Gone, bad)),
            // The rights are given back before the start, which was refused, or nobody knows them.
            Stand::Held { .. } => (
                Stand::Held {
                    for_administrators: false,
                },
                judged(bad),
            ),
            other @ (Stand::NotLooked
            | Stand::Others
            | Stand::Ours
            | Stand::Written(..)
            | Stand::Unclear(..)) => odd(other),
        },
        Event::Protection(Some(bad)) => match stand {
            Stand::Ours
            | Stand::Held { .. }
            | Stand::Written(Was::Ours, _)
            | Stand::Unclear(Was::Ours, _) => (stand, Act::Remove(bad)),
            other => odd(other),
        },
        Event::Protection(None) => match stand {
            Stand::Ours => (stand, Act::End(End::Unchanged)),
            Stand::Held { for_administrators } => {
                (stand, Act::End(End::Kept { for_administrators }))
            }
            Stand::Written(Was::Ours, _) => (
                stand,
                Act::End(End::Kept {
                    for_administrators: false,
                }),
            ),
            Stand::Unclear(Was::Ours, _) => (stand, Act::End(End::NotKnown(Was::Ours))),
            other => odd(other),
        },
        Event::MadeByAnother => match stand {
            Stand::Nothing | Stand::Gone => {
                let old_deleted = stand == Stand::Gone;
                (stand, Act::End(End::AnotherWasFaster { old_deleted }))
            }
            other => odd(other),
        },
        Event::TakenBack => match stand {
            Stand::Nothing => (stand, Act::End(End::NothingThere)),
            Stand::Gone => (stand, Act::End(End::OldDeleted)),
            other => odd(other),
        },
        Event::Written(look) => match before(&stand) {
            Some(was) => (Stand::Written(was, look), Act::GoOn),
            None => odd(stand),
        },
        Event::NoAnswer(why) => match before(&stand) {
            Some(was) => (Stand::Unclear(was, why), Act::GoOn),
            None => odd(stand),
        },
        Event::Runs | Event::StaysOff => match stand {
            Stand::Written(..) | Stand::Unclear(..) => (stand, Act::Done),
            other => odd(other),
        },
        Event::NotKnown => match stand {
            Stand::Written(was, _) => {
                let why = "nobody knows whether it runs".to_string();
                (Stand::Unclear(was, why), refused(was, None))
            }
            Stand::Unclear(was, _) => (stand, refused(was, None)),
            other => odd(other),
        },
        Event::Removed => match stand {
            Stand::Nothing | Stand::Written(Was::New, _) | Stand::Unclear(Was::New, _) => {
                (stand, Act::End(End::NothingThere))
            }
            Stand::Gone | Stand::Written(Was::Gone, _) | Stand::Unclear(Was::Gone, _) => {
                (stand, Act::End(End::OldDeleted))
            }
            Stand::Ours
            | Stand::Held { .. }
            | Stand::Written(Was::Ours, _)
            | Stand::Unclear(Was::Ours, _) => (stand, Act::End(End::Removed)),
            other @ (Stand::NotLooked | Stand::Others) => odd(other),
        },
        Event::NotRemoved(why) => (stand, Act::End(End::NotRemoved(why))),
    }
}

/// A service that was ours: only a wrong program removes it, and after every other failure the program is looked at, because the step may have
/// failed before the update came to it, and the service starts with the computer.
fn judged(bad: Option<ProvenBad>) -> Act {
    match bad {
        Some(bad) if bad.0 == Shown::WrongProgram => Act::Remove(bad),
        Some(_) | None => Act::LookAtProtection,
    }
}

/// A registration of the new version that isn't good. A new service goes for every proof, one that was ours only as [`judged`] says.
fn refused(was: Was, bad: Option<ProvenBad>) -> Act {
    match (was, bad) {
        (Was::Ours, bad) => judged(bad),
        (Was::New | Was::Gone, Some(bad)) => Act::Remove(bad),
        (Was::New | Was::Gone, None) => Act::End(End::NotKnown(was)),
    }
}

/// What was there before a registration that is written now; `None`: nothing is written in this state.
fn before(stand: &Stand) -> Option<Was> {
    match stand {
        Stand::Nothing => Some(Was::New),
        Stand::Held { .. } => Some(Was::Ours),
        Stand::Gone => Some(Was::Gone),
        Stand::NotLooked
        | Stand::Others
        | Stand::Ours
        | Stand::Written(..)
        | Stand::Unclear(..) => None,
    }
}

/// An event that can't happen in this state: a fault of the installer. Nothing is removed for it.
fn odd(stand: Stand) -> (Stand, Act) {
    log::error!(stand:? = stand; "install: this can't happen here, so the install ends and removes nothing");
    let was = match &stand {
        Stand::Written(was, _) | Stand::Unclear(was, _) => *was,
        Stand::NotLooked | Stand::Nothing => Was::New,
        Stand::Others | Stand::Ours | Stand::Held { .. } => Was::Ours,
        Stand::Gone => Was::Gone,
    };
    (stand, Act::End(End::NotKnown(was)))
}

/// What a look after the registration says.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadBack {
    /// It may still start: look again.
    Wait,
    /// What [`next`] judges.
    Says(Event),
}

/// Judges a look after the registration: a wrong program counts first, then that it runs. `unclear`: a step gave no answer, so what isn't there
/// yet may still come. `late`: the time is up. With [`Switch::Leave`] a service that is switched off is as it should be, once it is read that it
/// starts the right program.
pub(super) fn read_back(look: &Inspection, switch: Switch, unclear: bool, late: bool) -> ReadBack {
    let bad = ProvenBad::seen(look);
    if bad.as_ref().is_some_and(|bad| bad.0 == Shown::WrongProgram) {
        return ReadBack::Says(Event::Failed(bad));
    }
    let over = match (&look.registration, look.job) {
        (Registration::Registered, Job::Running) => return ReadBack::Says(Event::Runs),
        (Registration::SwitchedOff, _)
            if switch == Switch::Leave && look.points_here == Some(true) =>
        {
            return ReadBack::Says(Event::StaysOff);
        }
        (Registration::NeedsApproval | Registration::SwitchedOff | Registration::Absent, _)
        | (Registration::Registered, Job::Refused) => !unclear,
        (Registration::Unavailable(_), _)
        | (
            Registration::Registered,
            Job::Absent | Job::NotRunning | Job::Unknown | Job::Failed(_),
        ) => false,
    };
    match bad {
        _ if !over && !late => ReadBack::Wait,
        Some(bad) if !unclear => ReadBack::Says(Event::Failed(Some(bad))),
        Some(_) | None => ReadBack::Says(Event::NotKnown),
    }
}

/// Whether the service starts with the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AtBoot {
    /// It does.
    Starts,
    /// Somebody has to start it (Windows' "manual").
    ByHand,
    /// It is switched off.
    Off,
    /// Nothing is registered.
    NotThere,
    /// The system doesn't say.
    NotKnown,
}

impl AtBoot {
    pub(super) fn of(look: &Inspection) -> Self {
        match Start::of(look) {
            Some(Start::On) => Self::Starts,
            Some(Start::Manual) => Self::ByHand,
            Some(Start::Off) => Self::Off,
            None if look.registration == Registration::Absent => Self::NotThere,
            None => Self::NotKnown,
        }
    }
}

impl End {
    /// What is there now and what to do next. No other place says it.
    pub(super) fn words(&self, at_boot: AtBoot, switch: Switch, job: Job, os: Os) -> String {
        // A service that is gone and whose program goes on.
        let again = match job {
            Job::Running => {
                " Its old program still runs: restart the computer, then turn it on to install it again."
            }
            Job::Unknown => {
                " It isn't known whether its old program still runs: restart the computer, then turn it on to install it again."
            }
            Job::Absent | Job::NotRunning | Job::Refused | Job::Failed(_) => {
                " Turn it on to install it again."
            }
        };
        let settings = " Switch it on in System Settings > General > Login Items.";
        let anew = " Install it again; if it says the same then, remove the service first.";
        match self {
            Self::Unchanged => "Nothing was changed. Try again; if it says the same then, remove the service and install it again.".into(),
            Self::NotInstalled => {
                let next = match job {
                    Job::Running | Job::Unknown => again,
                    Job::Absent | Job::NotRunning | Job::Refused | Job::Failed(_) => {
                        " Turn it on to install it."
                    }
                };
                format!("The service isn't installed, so there is nothing to update.{next}")
            }
            Self::NothingThere => format!("No service is installed.{again}"),
            Self::OldDeleted => format!("The old service was deleted.{again}"),
            Self::MaybeDeleted => "It isn't known whether the old service was deleted. Install it again; if it says the same then, restart the computer first.".into(),
            Self::AnotherWasFaster { old_deleted } => format!(
                "{}The service of the other install stays as it is. Look whether it runs before you try again.",
                if *old_deleted { "The old service was deleted. " } else { "" }
            ),
            Self::Kept { for_administrators } => match at_boot {
                AtBoot::NotThere => format!("The service is no longer registered.{again}"),
                AtBoot::Off if os == Os::MacOs && switch == Switch::TurnOn => {
                    format!("The service stays registered, but it is switched off.{settings}")
                }
                AtBoot::Off => {
                    format!("The service stays registered, and it is switched off.{anew}")
                }
                AtBoot::Starts | AtBoot::ByHand | AtBoot::NotKnown => {
                    let boot = if at_boot == AtBoot::Starts {
                        " It starts with the computer."
                    } else {
                        ""
                    };
                    let who = if *for_administrators {
                        " Until it is installed again, only an administrator can start it."
                    } else {
                        " It may not run now."
                    };
                    format!("The service stays registered.{boot}{who}{anew}")
                }
            },
            Self::Removed => format!("The service was removed.{again}"),
            Self::NotRemoved(why) => format!(
                "The service could not be removed ({why}). Remove it, then turn it on to install it again."
            ),
            Self::NotKnown(_) if at_boot == AtBoot::NotThere => {
                format!("The service is not registered.{again}")
            }
            Self::NotKnown(was) => {
                let what = match was {
                    Was::New => "The registration stays.",
                    Was::Ours => "The service stays registered.",
                    Was::Gone => "The old service was deleted and a new one was made.",
                };
                format!("{what} It isn't known whether it runs. If it doesn't work, install it again.")
            }
        }
    }
}

/// Proof that a registration is of no use. The installer removes one only with it, and only what the OS answered makes one:
/// a question it did not answer removes nothing. Whether a service goes for it says [`next`]. Two removals stand outside, in the Windows backend:
/// a service that was never started and that is not what was written, or that nobody could check (`WindowsService::take_back`), and one that
/// can't be made like a new one (`Differs`). A service of another program goes without it: [`Stand::Others`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ProvenBad(Shown);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// It starts another program, or one that others could change, or the registration or the program is not what was written.
    WrongProgram,
    /// The OS didn't take it, doesn't start it, wants an approval or has it switched off. The program is right.
    NotInUse,
}

const WRONG: ProvenBad = ProvenBad(Shown::WrongProgram);
const NOT_IN_USE: ProvenBad = ProvenBad(Shown::NotInUse);

impl ProvenBad {
    /// From a look at a registration that did not pass: `None` when the look doesn't show what is registered or whether it runs.
    pub(super) fn seen(look: &Inspection) -> Option<Self> {
        // No `_` for a state, here and below: a new one has to be judged by whoever adds it.
        match (&look.registration, look.job) {
            (Registration::Unavailable(_), _) => None,
            (
                Registration::Registered | Registration::NeedsApproval | Registration::SwitchedOff,
                _,
            ) if look.points_here == Some(false) || look.definition_current == Some(false) => {
                Some(WRONG)
            }
            (Registration::Registered, Job::Unknown) => None,
            (
                Registration::Registered,
                Job::Absent | Job::Running | Job::NotRunning | Job::Refused | Job::Failed(_),
            )
            | (Registration::Absent | Registration::NeedsApproval | Registration::SwitchedOff, _) => {
                Some(NOT_IN_USE)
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
            | RegisterError::Declined => Some(NOT_IN_USE),
            RegisterError::NotAsWritten(look) => Self::seen(look),
            // It could not be deleted at once.
            RegisterError::TakenBack { left: Some(_), .. } => Some(NOT_IN_USE),
            RegisterError::TakenBack { left: None, .. }
            | RegisterError::MadeByAnother(_)
            | RegisterError::NoAnswer(_)
            | RegisterError::StillRunning(_)
            | RegisterError::Unavailable(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "stand_tests.rs"]
mod tests;
