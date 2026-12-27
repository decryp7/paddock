//! Where an install stands with the service, as one value ([`Stand`]), and the one function that says what happens next ([`next`]). It is pure:
//! the installer asks the system, waits and removes; what it learns comes here as an [`Event`]. A step that failed and an answer that isn't
//! known are events too, so no backend and no step decides about a removal by itself. What the person reads at the end stands in [`End::words`].

use super::files::Violation;
use super::trust::{Reason, Untrusted};
use crate::backend::{Inspection, Job, Registration, Rights, Start, Switch};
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

/// Who can start the service while an update holds it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanStart {
    /// As before the update: nothing was taken, or it was given back. After a set-up that was refused it may also be not known; the text says
    /// nothing about it in either case.
    AsBefore,
    /// Only an administrator, until the update is done.
    Administrators,
    /// It isn't known whether the users still can. The error that ended the update says why.
    NotKnown,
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
    Held(CanStart),
    /// What was there is deleted.
    Gone {
        /// The system never said that the job of the old one is gone.
        job_stays: bool,
    },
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
    HeldBack(CanStart),
    /// Its rights were changed by somebody.
    MustGo,
    /// What was there is deleted.
    Deleted,
    /// It is deleted, and until the time was up the system still held its job.
    JobStays,
    /// Whether it was deleted isn't known.
    MaybeDeleted,
    /// A step was refused or failed, or the job doesn't end; with what that says of the registration.
    Failed(Fault),
    /// The registration was refused, perhaps half way; with the same.
    NotWritten(Fault),
    /// The look after a failure at the folder, the program and, for one that wasn't touched yet, the rights on the service. `None`: others can't
    /// change them, or nobody could look.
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
    /// Can others change the folder, the program or the service? [`Event::Protection`] is the answer.
    LookAtProtection,
    /// Remove the registration. [`Event::Removed`] or [`Event::NotRemoved`] is the answer.
    Remove(Ticket),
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
    /// This install has made no service. If one is registered now, it is another install's.
    NothingMade {
        /// This install had deleted the old service before.
        old_deleted: bool,
    },
    /// What this install had made is removed again, so no service is registered.
    NothingThere,
    /// The same, and the old service was deleted before.
    OldDeleted,
    /// The old service was deleted, and the system never said that its job is gone. Whether the new one is registered isn't said.
    OldJobStays,
    /// What was registered before is another program's or damaged. It is still there. Nothing was changed.
    OthersStay,
    /// Nobody knows whether the old service was deleted.
    MaybeDeleted,
    /// Another install made the service. It is left alone.
    AnotherWasFaster {
        /// This install had deleted the old service before.
        old_deleted: bool,
    },
    /// The service that was there before stays. The update isn't done.
    Kept(CanStart),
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
        Event::HeldBack(can_start) => match stand {
            Stand::Ours => (Stand::Held(can_start), Act::GoOn),
            other => odd(other),
        },
        Event::MustGo => match stand {
            Stand::Ours => (Stand::Others, Act::GoOn),
            other => odd(other),
        },
        Event::Deleted => match stand {
            Stand::Others | Stand::Held(_) => (Stand::Gone { job_stays: false }, Act::GoOn),
            other => odd(other),
        },
        Event::JobStays => match stand {
            Stand::Gone { .. } => (Stand::Gone { job_stays: true }, Act::GoOn),
            other => odd(other),
        },
        Event::MaybeDeleted => match stand {
            Stand::Held(_) => (
                Stand::Unclear(Was::Gone, "the delete gave no answer".into()),
                Act::End(End::MaybeDeleted),
            ),
            other => odd(other),
        },
        Event::Failed(fault) => match stand {
            Stand::NotLooked => (stand, Act::End(End::Unchanged)),
            Stand::Gone { job_stays: true } => (stand, Act::End(End::OldJobStays)),
            Stand::Nothing | Stand::Gone { job_stays: false } => {
                let old_deleted = stand != Stand::Nothing;
                (stand, Act::End(End::NothingMade { old_deleted }))
            }
            Stand::Others | Stand::Ours | Stand::Held(_) => (stand, judged(fault)),
            Stand::Written(was, _) => (stand, refused(was, fault)),
            // It may still come into use.
            Stand::Unclear(was, _) => (
                stand,
                match fault {
                    Fault::NotInUse => refused(was, Fault::NotKnown),
                    fault @ (Fault::Proven(_) | Fault::NotKnown) => refused(was, fault),
                },
            ),
        },
        Event::NotWritten(fault) => match stand {
            Stand::Nothing => (stand, refused(Was::New, fault)),
            Stand::Gone { .. } => (stand, refused(Was::Gone, fault)),
            // The rights are given back before the start, which was refused, or nobody knows them.
            Stand::Held(_) => (Stand::Held(CanStart::AsBefore), judged(fault)),
            other @ (Stand::NotLooked
            | Stand::Others
            | Stand::Ours
            | Stand::Written(..)
            | Stand::Unclear(..)) => odd(other),
        },
        Event::Protection(Some(bad)) => match stand {
            Stand::Others
            | Stand::Ours
            | Stand::Held(_)
            | Stand::Written(Was::Ours, _)
            | Stand::Unclear(Was::Ours, _) => (stand, Act::Remove(Ticket(Why::Proven(bad)))),
            other => odd(other),
        },
        Event::Protection(None) => match stand {
            Stand::Others => (stand, Act::End(End::OthersStay)),
            Stand::Ours => (stand, Act::End(End::Unchanged)),
            Stand::Held(can_start) => (stand, Act::End(End::Kept(can_start))),
            Stand::Written(Was::Ours, _) => (stand, Act::End(End::Kept(CanStart::AsBefore))),
            Stand::Unclear(Was::Ours, _) => (stand, Act::End(End::NotKnown(Was::Ours))),
            other => odd(other),
        },
        Event::MadeByAnother => match stand {
            // What the system holds is the old one's.
            Stand::Gone { job_stays: true } => (stand, Act::End(End::OldJobStays)),
            Stand::Nothing | Stand::Gone { job_stays: false } => {
                let old_deleted = stand != Stand::Nothing;
                (stand, Act::End(End::AnotherWasFaster { old_deleted }))
            }
            // What was ours is there now with the other install's job. Whether it is right is asked as after every refused step.
            Stand::Held(_) => (stand, Act::LookAtProtection),
            other => odd(other),
        },
        Event::TakenBack => match stand {
            Stand::Nothing => (stand, Act::End(End::NothingThere)),
            Stand::Gone { .. } => (stand, Act::End(End::OldDeleted)),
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
                (Stand::Unclear(was, why), refused(was, Fault::NotKnown))
            }
            Stand::Unclear(was, _) => (stand, refused(was, Fault::NotKnown)),
            other => odd(other),
        },
        Event::Removed => match stand {
            Stand::Nothing | Stand::Written(Was::New, _) | Stand::Unclear(Was::New, _) => {
                (stand, Act::End(End::NothingThere))
            }
            Stand::Gone { .. } | Stand::Written(Was::Gone, _) | Stand::Unclear(Was::Gone, _) => {
                (stand, Act::End(End::OldDeleted))
            }
            Stand::Others
            | Stand::Ours
            | Stand::Held(_)
            | Stand::Written(Was::Ours, _)
            | Stand::Unclear(Was::Ours, _) => (stand, Act::End(End::Removed)),
            Stand::NotLooked => odd(stand),
        },
        Event::NotRemoved(why) => (stand, Act::End(End::NotRemoved(why))),
    }
}

/// A service that was there before: only a proof removes it. After every other failure the program is looked at, because the step may have
/// failed before the update came to it, and the service starts with the computer.
fn judged(fault: Fault) -> Act {
    match fault {
        Fault::Proven(bad) => Act::Remove(Ticket(Why::Proven(bad))),
        Fault::NotInUse | Fault::NotKnown => Act::LookAtProtection,
    }
}

/// A registration of the new version that isn't good. One that was ours goes only as [`judged`] says. What this install has made itself goes
/// after a clear answer too: half made it could run with more rights than planned.
fn refused(was: Was, fault: Fault) -> Act {
    match (was, fault) {
        (Was::Ours, fault) => judged(fault),
        (Was::New | Was::Gone, Fault::Proven(bad)) => Act::Remove(Ticket(Why::Proven(bad))),
        (Was::New | Was::Gone, Fault::NotInUse) => Act::Remove(Ticket(Why::MadeNow)),
        (Was::New | Was::Gone, Fault::NotKnown) => Act::End(End::NotKnown(was)),
    }
}

/// What was there before a registration that is written now; `None`: nothing is written in this state.
fn before(stand: &Stand) -> Option<Was> {
    match stand {
        Stand::Nothing => Some(Was::New),
        Stand::Held(_) => Some(Was::Ours),
        Stand::Gone { .. } => Some(Was::Gone),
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
        Stand::Others | Stand::Ours | Stand::Held(_) => Was::Ours,
        Stand::Gone { .. } => Was::Gone,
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

/// Judges a look after the registration: another program counts first, then that it runs. `unclear`: a step gave no answer, so what isn't there
/// yet may still come. `late`: the time is up. With [`Switch::Leave`] a service that is switched off is as it should be, once it is read that it
/// starts the right program. Another text is no fault here: another version may have written it since ([`Fault::not_written`]).
pub(super) fn read_back(look: &Inspection, switch: Switch, unclear: bool, late: bool) -> ReadBack {
    if let Some(bad) = ProvenBad::another_program(look) {
        return ReadBack::Says(Event::Failed(Fault::Proven(bad)));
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
    match Fault::idle(look) {
        _ if !over && !late => ReadBack::Wait,
        // With another text it is another version's by now.
        fault @ Fault::NotInUse if !unclear && look.definition_current != Some(false) => {
            ReadBack::Says(Event::Failed(fault))
        }
        Fault::NotInUse | Fault::NotKnown | Fault::Proven(_) => ReadBack::Says(Event::NotKnown),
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
        // Settings offers no removal of a service that is switched off, and a restart doesn't help against every reason.
        let if_again = if at_boot == AtBoot::Off {
            "if it says the same then, repair the reason named above first; a restart of the computer helps when the system gave no answer"
        } else {
            "if it says the same then, remove the service first"
        };
        let anew = format!(" Install it again; {if_again}.");
        let gone = |old_deleted: &bool| {
            if *old_deleted {
                "The old service was deleted."
            } else {
                "No service is installed."
            }
        };
        match self {
            Self::Unchanged => format!("Nothing was changed. Try again; {if_again}."),
            Self::OthersStay => format!(
                "Nothing was changed. A service is still registered that does not start this program. Try again; {if_again}."
            ),
            // The package's unit is there also when nobody uses it.
            Self::NothingMade { old_deleted }
                if os == Os::Linux
                    || matches!(at_boot, AtBoot::NotThere | AtBoot::NotKnown) =>
            {
                let what = if *old_deleted {
                    gone(old_deleted)
                } else {
                    // Also true when nobody could look.
                    "No service was installed."
                };
                format!("{what}{again}")
            }
            Self::NotInstalled => {
                let next = match job {
                    Job::Running | Job::Unknown => again,
                    Job::Absent | Job::NotRunning | Job::Refused | Job::Failed(_) => {
                        " Turn it on to install it."
                    }
                };
                format!("The service isn't installed, so there is nothing to update.{next}")
            }
            Self::NothingThere => format!("{}{again}", gone(&false)),
            Self::OldDeleted => format!("{}{again}", gone(&true)),
            Self::OldJobStays => {
                let next = match job {
                    Job::Absent | Job::Running | Job::Unknown => again,
                    Job::NotRunning | Job::Refused | Job::Failed(_) => {
                        " The system still holds it: restart the computer, then turn it on to install it again."
                    }
                };
                format!("{}{next}", gone(&true))
            }
            Self::MaybeDeleted => "It isn't known whether the old service was deleted. Install it again; if it says the same then, restart the computer first.".into(),
            Self::AnotherWasFaster { old_deleted } | Self::NothingMade { old_deleted } => format!(
                "{}The service that is registered now is not this install's, and it stays as it is. Look whether it runs before you try again.",
                if *old_deleted { "The old service was deleted. " } else { "" }
            ),
            Self::Kept(can_start) => match at_boot {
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
                    let who = match can_start {
                        CanStart::Administrators => {
                            " Until it is installed again, only an administrator can start it."
                        }
                        CanStart::AsBefore => " It may not run now.",
                        // The cause before this text says it, and it isn't stopped yet.
                        CanStart::NotKnown => "",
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

/// Proof that a registration must not stay. There are three, each one read, and no other way to get one: others can change the program or the
/// service itself ([`open`](Self::open), [`untrusted`](Self::untrusted), [`changed`](Self::changed)), another program is registered
/// ([`another_program`](Self::another_program)), or it isn't what this install wrote right before ([`Fault::not_written`]). Whether a service
/// goes for it says [`next`]. Three removals stand outside, in the Windows backend: a service that was never started and that is not what was
/// written, or that nobody could check (`WindowsService::take_back`), one that can't be made like a new one (`Differs`), and one whose rights
/// were changed (`Held::MustGo`). A service of another program goes without it when the new one takes its place: [`Stand::Others`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ProvenBad(Proof);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// Others than an administrator can change its program, put one in its empty place, or change the service: its rights aren't ours.
    Open,
    /// It starts another program.
    AnotherProgram,
    /// It was read right after this install wrote it, and it isn't what was written. Another version that writes between the two counts as
    /// this too, so its registration goes: a known limit, and the time between is short.
    NotAsWritten,
}

/// What lets the installer remove a registration. Only [`next`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Ticket(Why);

#[derive(Debug, PartialEq, Eq)]
enum Why {
    Proven(ProvenBad),
    /// This install made it, and the system said clearly that it isn't in use.
    MadeNow,
}

/// What a failure says of the registration.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// It must not stay.
    Proven(ProvenBad),
    /// The system didn't take it, doesn't start it, wants an approval or has it switched off. The program is right.
    NotInUse,
    /// Nothing.
    NotKnown,
}

impl From<Option<ProvenBad>> for Fault {
    fn from(bad: Option<ProvenBad>) -> Self {
        bad.map_or(Self::NotKnown, Self::Proven)
    }
}

impl ProvenBad {
    /// The folder or the program could be changed by others. One that isn't there says nothing by itself: ask who could make it.
    pub(super) fn open(why: &Violation) -> Option<Self> {
        match why {
            Violation::Missing => None,
            Violation::WrongKind(_) | Violation::NotRoot(_) | Violation::Writable(_) => {
                Some(Self(Proof::Open))
            }
        }
    }

    /// The same by the trust rule of Windows: `None` also when it could not look.
    pub(super) fn untrusted(why: &Untrusted) -> Option<Self> {
        match &why.reason {
            Reason::Missing | Reason::Unreadable(_) => None,
            Reason::Link
            | Reason::WrongKind(_)
            | Reason::UntrustedOwner(_)
            | Reason::NullDacl
            | Reason::Grants { .. }
            | Reason::Writable(_)
            | Reason::AclWrite
            | Reason::OutsideRoot
            | Reason::Redirected(_) => Some(Self(Proof::Open)),
        }
    }

    /// The rights on the service are not the ones it was given.
    pub(super) fn changed(rights: &Rights) -> Option<Self> {
        match rights {
            Rights::Changed(_) => Some(Self(Proof::Open)),
            Rights::Ours | Rights::NotStated | Rights::NotKnown(_) => None,
        }
    }

    /// The registration names another program.
    pub(super) fn another_program(look: &Inspection) -> Option<Self> {
        (Fault::was_read(look) && look.points_here == Some(false))
            .then_some(Self(Proof::AnotherProgram))
    }
}

impl Fault {
    fn was_read(look: &Inspection) -> bool {
        // No `_` for a state, here and below: a new one has to be judged by whoever adds it.
        match look.registration {
            Registration::Registered | Registration::NeedsApproval | Registration::SwitchedOff => {
                true
            }
            Registration::Absent | Registration::Unavailable(_) => false,
        }
    }

    /// From a look at a registration that did not pass: whether the look says that it isn't in use.
    fn idle(look: &Inspection) -> Self {
        match (&look.registration, look.job) {
            (Registration::Unavailable(_), _) | (Registration::Registered, Job::Unknown) => {
                Self::NotKnown
            }
            (
                Registration::Registered,
                Job::Absent | Job::Running | Job::NotRunning | Job::Refused | Job::Failed(_),
            )
            | (Registration::Absent | Registration::NeedsApproval | Registration::SwitchedOff, _) => {
                Self::NotInUse
            }
        }
    }

    /// From a registration that did not go through: only a kind that carries an answer of the OS says something.
    pub(super) fn not_written(error: &RegisterError) -> Self {
        match error {
            RegisterError::Refused(_)
            | RegisterError::NeedsApproval
            | RegisterError::NeedsElevation
            | RegisterError::Declined => Self::NotInUse,
            // The write went well, and this was read right after it.
            RegisterError::NotAsWritten(look) => match ProvenBad::another_program(look) {
                Some(bad) => Self::Proven(bad),
                None if Self::was_read(look) && look.definition_current == Some(false) => {
                    Self::Proven(ProvenBad(Proof::NotAsWritten))
                }
                None => Self::idle(look),
            },
            // It could not be deleted at once.
            RegisterError::TakenBack { left: Some(_), .. } => Self::NotInUse,
            RegisterError::TakenBack { left: None, .. }
            | RegisterError::MadeByAnother(_)
            | RegisterError::NoAnswer(_)
            | RegisterError::NothingWritten(_)
            | RegisterError::StillRunning(_)
            | RegisterError::Unavailable(_) => Self::NotKnown,
        }
    }
}

#[cfg(test)]
#[path = "stand_tests.rs"]
mod tests;
