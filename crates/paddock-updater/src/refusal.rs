//! Why an update was not installed: one list for every kind of package, and one function, [`Refusal::says`], for its words and the next step.
//!
//! `paddock-setup`, which runs with raised rights, hands over only the number of a refusal ([`Refusal::code`]). The words are made on the
//! user's side, so that nothing it saw gets out with them.

use crate::next::{AGAIN_OR_BY_HAND, ANEW, BY_HAND, FREE_SPACE, Next, Step, again, only, quit};
use crate::packaging::Packaging::{self, App, AppImage, Deb, Rpm, Setup};
use crate::rules::Misfit;
use crate::signature::VerifyError;

/// Why an update was not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The build has no update key.
    NoKey,
    /// Another update of this app is at work.
    Busy,
    /// The installed app is not where it has to be, or nothing is known of it.
    InstallDir,
    /// The download is not one that may be used: no plain file, not the user's, or not on this computer.
    SourceNotLocal,
    /// The download is larger than announced, or than any update may be.
    TooLarge,
    /// A read, write or system call failed.
    Io,
    /// Wrong key, damaged file or the wrong signed version.
    SignatureInvalid,
    /// The installed version is the same or a newer one.
    NotNewer,
    /// The installer that was checked could not be started.
    StartFailed,
    /// Validly signed, but for another app or another kind of package.
    WrongProduct,
    /// The lock could not be made safely.
    Squatted,
    /// The installer, or the system's package program, ended without having installed it.
    InstallerEnded,
    /// The folder for updates could not be made safe.
    UpdatesFolder,
    /// Whether another update is at work could not be found out.
    LockUnknown,
    /// No room on the disk.
    DiskFull,
    /// The system installs or removes something else.
    PackagesBusy,
    /// The system knows no package that the app belongs to.
    NoPackage,
    /// The setup program can't write to its folder for updates.
    NoFolder,
    /// The user may not change the folder that the app lies in.
    NotWritable,
    /// The disk has no step in which a new app and an old one change places.
    CantExchange,
    /// Somebody else put another file in the place of the running app.
    Replaced,
    /// The package can't be read, or what is in it is not whole.
    Broken,
    /// The setup program is missing, or others than an administrator may change it.
    SetupUnsafe,
    /// The user did not give the permission.
    Declined,
    /// The user may not give it.
    NotAllowed,
    /// The system has nothing that could ask for it.
    NoPrompt,
    /// The setup program could not be started.
    NotStarted,
    /// The setup program failed before it began with the update.
    SetupFailed,
    /// Nobody knows how it ended.
    NotKnown,
}

/// What the user reads of a [`Refusal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Says {
    /// What is wrong.
    pub what: &'static str,
    /// Where more of it stands, or that it stands nowhere, when the setup program ran.
    pub log: Option<&'static str>,
    /// What helps.
    pub next: Next,
}

/// The computer has to be started again first. A failed install is told at one start only, so after it there is nothing to try again.
const RESTART: Next = Next::new(
    &[Step::Check],
    "Restart the computer, start the app again and click {check}.",
);

impl Refusal {
    /// Every refusal.
    pub const ALL: [Refusal; 29] = [
        Refusal::NoKey,
        Refusal::Busy,
        Refusal::InstallDir,
        Refusal::SourceNotLocal,
        Refusal::TooLarge,
        Refusal::Io,
        Refusal::SignatureInvalid,
        Refusal::NotNewer,
        Refusal::StartFailed,
        Refusal::WrongProduct,
        Refusal::Squatted,
        Refusal::InstallerEnded,
        Refusal::UpdatesFolder,
        Refusal::LockUnknown,
        Refusal::DiskFull,
        Refusal::PackagesBusy,
        Refusal::NoPackage,
        Refusal::NoFolder,
        Refusal::NotWritable,
        Refusal::CantExchange,
        Refusal::Replaced,
        Refusal::Broken,
        Refusal::SetupUnsafe,
        Refusal::Declined,
        Refusal::NotAllowed,
        Refusal::NoPrompt,
        Refusal::NotStarted,
        Refusal::SetupFailed,
        Refusal::NotKnown,
    ];

    /// Its number: the exit code of `paddock-setup` (20 to 39), and what the app remembers until its next start.
    pub fn code(self) -> i32 {
        match self {
            Refusal::NoKey => 20,
            Refusal::Busy => 21,
            Refusal::InstallDir => 22,
            Refusal::SourceNotLocal => 23,
            Refusal::TooLarge => 24,
            Refusal::Io => 25,
            Refusal::SignatureInvalid => 26,
            Refusal::NotNewer => 27,
            Refusal::StartFailed => 28,
            Refusal::WrongProduct => 29,
            Refusal::Squatted => 30,
            Refusal::InstallerEnded => 31,
            Refusal::UpdatesFolder => 32,
            Refusal::LockUnknown => 33,
            Refusal::DiskFull => 34,
            Refusal::PackagesBusy => 35,
            Refusal::NoPackage => 36,
            Refusal::NoFolder => 37,
            // Only the app itself finds these out.
            Refusal::NotWritable => 40,
            Refusal::CantExchange => 41,
            Refusal::Replaced => 42,
            Refusal::Broken => 43,
            Refusal::SetupUnsafe => 44,
            Refusal::Declined => 45,
            Refusal::NotAllowed => 46,
            Refusal::NoPrompt => 47,
            Refusal::NotStarted => 48,
            Refusal::SetupFailed => 49,
            Refusal::NotKnown => 50,
        }
    }

    /// The refusal with this number.
    pub fn from_code(code: i32) -> Option<Refusal> {
        Refusal::ALL.into_iter().find(|r| r.code() == code)
    }

    /// The refusal behind an exit code of `paddock-setup apply-update`: its own ones, wrong arguments (4) and a failure at its start (5).
    /// `None` for a code that it never gives. Other commands of the program and the installer have codes that overlap, so how it ended is not
    /// known then.
    pub fn of_setup(code: i32) -> Option<Refusal> {
        match code {
            4 | 5 => Some(Refusal::SetupFailed),
            20..=39 => Refusal::from_code(code),
            _ => None,
        }
    }

    /// What the user reads when an update of this kind of package was refused. A new refusal has to get its words here: there is no arm for
    /// the rest.
    pub fn says(self, way: Packaging) -> Says {
        let log = match way {
            Setup => Some("The reason is in setup.log in the install folder's updates folder."),
            Deb | Rpm => {
                Some("The reason is in setup.log, in the app's own folder below /var/lib.")
            }
            App | AppImage => None,
        };
        let says = |what, next| Says {
            what,
            log: None,
            next,
        };
        let logged = |what, next| Says { what, log, next };
        // The setup program for Linux ended before it had a log.
        let no_log = |what, next| Says {
            what,
            log: matches!(way, Deb | Rpm).then_some("There is no log of it."),
            next,
        };
        match self {
            Refusal::NoKey => says(
                "This copy of the app has no key to check an update with.",
                BY_HAND,
            ),
            Refusal::Busy => says(
                "Another update of this app is running.",
                again("Wait until it has ended, then click {again}."),
            ),
            Refusal::InstallDir => match way {
                Setup => says(
                    "This copy is not installed in a protected Program Files folder.",
                    BY_HAND,
                ),
                Deb | Rpm => logged(
                    "The system doesn't say in which version this app is installed.",
                    BY_HAND,
                ),
                App | AppImage => says("The installed app can't be looked at.", BY_HAND),
            },
            Refusal::SourceNotLocal => match way {
                Setup => says(
                    "The update must be on this PC's own disk, with no link on the way to it.",
                    BY_HAND,
                ),
                Deb | Rpm => says(
                    "The download is no file of yours that an administrator may read.",
                    BY_HAND,
                ),
                App | AppImage => says("The download can't be read.", ANEW),
            },
            Refusal::TooLarge => says("The downloaded update is larger than announced.", ANEW),
            Refusal::Io => logged("A file could not be read or written.", AGAIN_OR_BY_HAND),
            Refusal::SignatureInvalid => says(
                "The downloaded update did not pass the signature check.",
                ANEW,
            ),
            Refusal::NotNewer => says(
                "The installed version is as new as the update, or newer.",
                quit("Click {quit}, then start the app again to use the installed version."),
            ),
            Refusal::StartFailed => logged("The installer could not be started.", AGAIN_OR_BY_HAND),
            Refusal::WrongProduct => says(
                "The downloaded update is one for another app, or for another way of installing it.",
                ANEW,
            ),
            Refusal::Squatted => logged("The installer lock could not be made safely.", RESTART),
            Refusal::InstallerEnded => match way {
                Setup | App | AppImage => logged(
                    "The installer stopped before it finished.",
                    AGAIN_OR_BY_HAND,
                ),
                Deb | Rpm => logged(
                    "The system's package program did not install the update.",
                    Next::new(
                        &[Step::Again, Step::Releases],
                        "Read the reason there. If the disk is full, free some space and click {again}. Otherwise download the new version from the releases page, and install it by hand.",
                    ),
                ),
            },
            Refusal::UpdatesFolder => match way {
                Setup => logged(
                    "The updates folder in the install folder could not be made safe.",
                    Next::new(
                        &[Step::Check],
                        "Restart the computer, start the app again and click {check}. If that doesn't help, an administrator can delete that folder.",
                    ),
                ),
                Deb | Rpm | App | AppImage => no_log(
                    "The app's folder below /var/lib can be changed by others than the administrator.",
                    BY_HAND,
                ),
            },
            Refusal::LockUnknown => logged(
                "It is not known whether another update of this app is running.",
                RESTART,
            ),
            Refusal::DiskFull => says("There is not enough room on the disk.", FREE_SPACE),
            Refusal::PackagesBusy => says(
                "The system is installing or removing something else.",
                again("Wait until the system's own updates are through, then click {again}."),
            ),
            Refusal::NotWritable => says(
                "You may not change the folder that the app lies in.",
                match way {
                    App => quit(
                        "Click {quit}, move the app to a folder that you may change, for example Applications in your home folder, and start it from there.",
                    ),
                    AppImage => quit(
                        "Click {quit}, move the app's file to a folder that you may change, for example your home folder, and start it from there.",
                    ),
                    Deb | Rpm | Setup => BY_HAND,
                },
            ),
            Refusal::CantExchange => says(
                "This disk can't put a new app in the place of an old one.",
                BY_HAND,
            ),
            Refusal::Replaced => says(
                "The app was replaced while it was running, so it stays as it is now.",
                quit("Click {quit}, then start the app again."),
            ),
            Refusal::Broken => says("The downloaded update is damaged.", ANEW),
            Refusal::SetupUnsafe => says(
                "The setup program of this app is missing, or others than an administrator may change it.",
                BY_HAND,
            ),
            Refusal::Declined if way == Setup => says(
                "Windows permission was declined.",
                again(
                    "Click {again} and choose Yes in the Windows prompt. A standard user needs an administrator's name and password.",
                ),
            ),
            Refusal::Declined => says(
                "No password was given, so nothing was changed.",
                again("Click {again}, and give an administrator's password."),
            ),
            Refusal::NotAllowed => says(
                "You may not install programs on this computer.",
                only("Ask an administrator to install the update."),
            ),
            Refusal::NoPrompt => says("The system can't ask for a password here.", BY_HAND),
            Refusal::NotStarted => {
                says("The setup program could not be started.", AGAIN_OR_BY_HAND)
            }
            Refusal::SetupFailed => match way {
                Deb | Rpm => no_log(
                    "The setup program did not understand what this app asked for, so it did nothing.",
                    BY_HAND,
                ),
                Setup | App | AppImage => logged(
                    "The setup program failed before it began.",
                    AGAIN_OR_BY_HAND,
                ),
            },
            Refusal::NoPackage => no_log(
                "The system knows no package that this app belongs to, so it can't be replaced.",
                BY_HAND,
            ),
            Refusal::NoFolder => no_log(
                "The update could not be prepared: the setup program can't write to /var/lib.",
                BY_HAND,
            ),
            Refusal::NotKnown => says(
                "It is not known whether the update was installed.",
                Next::new(
                    &[Step::Quit, Step::Check],
                    "Click {quit}, and start the app again in a few minutes. If it is still the old version, click {check}.",
                ),
            ),
        }
    }
}

impl From<Misfit> for Refusal {
    fn from(misfit: Misfit) -> Refusal {
        match misfit {
            Misfit::OtherVersion { .. } => Refusal::SignatureInvalid,
            Misfit::OtherProduct { .. }
            | Misfit::OtherPackaging { .. }
            | Misfit::OtherInside { .. }
            | Misfit::SaysNothing => Refusal::WrongProduct,
            Misfit::NotNewer { .. } => Refusal::NotNewer,
        }
    }
}

impl From<&VerifyError> for Refusal {
    fn from(why: &VerifyError) -> Refusal {
        match why {
            VerifyError::Invalid(_) => Refusal::SignatureInvalid,
            VerifyError::OtherProduct(_) => Refusal::WrongProduct,
            VerifyError::Io(_) | VerifyError::Cancelled => Refusal::Io,
        }
    }
}

impl From<&std::io::Error> for Refusal {
    fn from(why: &std::io::Error) -> Refusal {
        match why.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
                Refusal::DiskFull
            }
            _ => Refusal::Io,
        }
    }
}
